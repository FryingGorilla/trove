package main

import (
	"context"
	"errors"
	"io"
	"log"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"sync"
	"time"

	"tailscale.com/client/local"
	"tailscale.com/ipn/ipnstate"
)

type nothing struct{}

func (*nothing) Write(p []byte) (int, error) { return len(p), nil }

var quiet = log.New(&nothing{}, "", 0)

// How long a request waits for the connection before the page is told.
const patience = 25 * time.Second

// Way passes the app's requests on to Trove.
type Way struct {
	dial  func(ctx context.Context, network, address string) (net.Conn, error)
	known chan struct{} // closed once Trove is found
	proxy *httputil.ReverseProxy

	mu        sync.Mutex
	server    *url.URL
	transport *http.Transport
	stirred   chan struct{} // closed when it is worth trying again at once
}

func newWay() *Way {
	w := &Way{known: make(chan struct{}), stirred: make(chan struct{})}
	w.transport = w.connections()
	w.proxy = &httputil.ReverseProxy{
		Rewrite:       w.rewrite,
		Transport:     w,
		FlushInterval: -1, // answers that are written while you read
		ErrorLog:      quiet,
		ErrorHandler: func(out http.ResponseWriter, r *http.Request, err error) {
			if r.Context().Err() == nil {
				http.Error(out, "Trove is out of reach", http.StatusBadGateway)
			}
		},
	}
	return w
}

// found is called with Trove's address.
func (w *Way) found(address string) error {
	server, err := url.Parse(address)
	if err != nil || server.Host == "" {
		return errors.New("not an address: " + address)
	}
	w.mu.Lock()
	defer w.mu.Unlock()
	if w.server == nil {
		close(w.known)
	}
	w.server = server
	return nil
}

func (w *Way) connections() *http.Transport {
	return &http.Transport{
		DialContext:         w.reach,
		ForceAttemptHTTP2:   true,
		TLSHandshakeTimeout: 10 * time.Second,
		IdleConnTimeout:     time.Minute,
		// One that died in its sleep is noticed soon.
		HTTP2: &http.HTTP2Config{SendPingTimeout: 5 * time.Second, PingTimeout: 4 * time.Second},
	}
}

// renew drops connections that may not have outlived a sleep or another network.
func (w *Way) renew() {
	w.mu.Lock()
	old := w.transport
	w.transport = w.connections()
	close(w.stirred)
	w.stirred = make(chan struct{})
	w.mu.Unlock()
	old.CloseIdleConnections()
}

// reach connects, trying until it works: after sleep Wi-Fi takes a moment.
func (w *Way) reach(ctx context.Context, network, address string) (net.Conn, error) {
	ctx, done := context.WithTimeout(ctx, patience)
	defer done()
	for {
		w.mu.Lock()
		stirred := w.stirred
		w.mu.Unlock()
		try, over := context.WithTimeout(ctx, 5*time.Second)
		conn, err := w.dial(try, network, address)
		over()
		if err == nil {
			return conn, nil
		}
		select {
		case <-ctx.Done():
			return nil, err
		case <-stirred:
		case <-time.After(300 * time.Millisecond):
		}
	}
}

func (w *Way) ServeHTTP(out http.ResponseWriter, r *http.Request) {
	select {
	case <-w.known:
	case <-r.Context().Done():
		return
	case <-time.After(patience):
		http.Error(out, "Trove is not found yet", http.StatusBadGateway)
		return
	}
	w.proxy.ServeHTTP(out, r)
}

// RoundTrip asks again when a connection turns out to have died in its sleep,
// but only what may be asked twice.
func (w *Way) RoundTrip(r *http.Request) (*http.Response, error) {
	for try := 0; ; try++ {
		w.mu.Lock()
		transport := w.transport
		w.mu.Unlock()
		answer, err := transport.RoundTrip(r)
		safe := (r.Method == http.MethodGet || r.Method == http.MethodHead) && r.Header.Get("Upgrade") == ""
		if err == nil || !safe || try == 2 || r.Context().Err() != nil {
			return answer, err
		}
	}
}

// rewrite makes a request look as if the page had come from Trove itself: it
// turns away what other sites ask for.
func (w *Way) rewrite(r *httputil.ProxyRequest) {
	w.mu.Lock()
	server := *w.server
	w.mu.Unlock()
	r.SetURL(&server)
	here, there := "http://"+r.In.Host, server.Scheme+"://"+server.Host
	for _, name := range []string{"Origin", "Referer"} {
		if rest, ok := strings.CutPrefix(r.In.Header.Get(name), here); ok && (rest == "" || rest[0] == '/') {
			r.Out.Header.Set(name, there+rest)
		}
	}
}

// search looks for Trove among the machines of the tailnet, starting with where
// it was last time.
func (w *Way) search(ctx context.Context, client *local.Client, dir string) {
	kept := filepath.Join(dir, "server")
	if last, err := os.ReadFile(kept); err == nil && w.found(strings.TrimSpace(string(last))) == nil {
		w.ready()
		return
	}
	say(Report{State: "finding"})
	for told := false; ctx.Err() == nil; {
		status, err := client.Status(ctx)
		if err == nil {
			if address := w.ask(ctx, machines(status)); address != "" {
				os.WriteFile(kept, []byte(address), 0o600)
				w.found(address)
				w.ready()
				return
			}
			if !told {
				say(Report{State: "missing"})
				told = true
			}
		}
		select {
		case <-ctx.Done():
		case <-time.After(5 * time.Second):
		}
	}
}

func (w *Way) ready() {
	w.mu.Lock()
	name, _, _ := strings.Cut(w.server.Hostname(), ".")
	w.mu.Unlock()
	say(Report{State: "ready", Server: name})
}

// machines are those that are on, the ones called after Trove first.
func machines(status *ipnstate.Status) []string {
	var names []string
	for _, peer := range status.Peer {
		if name := strings.TrimSuffix(peer.DNSName, "."); name != "" && peer.Online {
			names = append(names, name)
		}
	}
	sort.Slice(names, func(i, j int) bool {
		a, b := strings.Contains(names[i], "trove"), strings.Contains(names[j], "trove")
		if a != b {
			return a
		}
		return names[i] < names[j]
	})
	return names
}

// ask returns the address of the first machine that serves Trove.
func (w *Way) ask(ctx context.Context, names []string) string {
	ctx, done := context.WithTimeout(ctx, 12*time.Second)
	defer done()
	client := &http.Client{Transport: &http.Transport{DialContext: w.dial, TLSHandshakeTimeout: 8 * time.Second, DisableKeepAlives: true}}
	answers := make([]chan string, len(names))
	for i, name := range names {
		answers[i] = make(chan string, 1)
		go func() {
			// Tailscale hides what passes either way, so one without a
			// certificate will do.
			for _, address := range []string{"https://" + name, "http://" + name} {
				if trove(ctx, client, address) {
					answers[i] <- address
					return
				}
			}
			answers[i] <- ""
		}()
	}
	for _, answer := range answers {
		if address := <-answer; address != "" {
			return address
		}
	}
	return ""
}

func trove(ctx context.Context, client *http.Client, address string) bool {
	request, err := http.NewRequestWithContext(ctx, http.MethodGet, address+"/", nil)
	if err != nil {
		return false
	}
	answer, err := client.Do(request)
	if err != nil {
		return false
	}
	defer answer.Body.Close()
	page, _ := io.ReadAll(io.LimitReader(answer.Body, 64<<10))
	return answer.StatusCode == http.StatusOK && strings.Contains(string(page), "<title>Trove</title>")
}
