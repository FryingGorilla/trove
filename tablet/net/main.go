// The tablet's way to Trove: a node of its own in your tailnet, inside the app.
//
// The app shows http://127.0.0.1:8097 and every request goes on to Trove through
// Tailscale. Requests wait while the connection comes up after sleep, so the page
// never notices that it was gone.
//
// It tells the app how it is doing in lines of JSON, and is told "net" (the
// network changed), "sleep" and "wake". It ends with the app.
package main

import (
	"bufio"
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"net"
	"net/http"
	"os"
	"os/signal"
	"runtime/debug"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/skip2/go-qrcode"
	"tailscale.com/envknob"
	"tailscale.com/ipn"
	"tailscale.com/tsnet"

	_ "tailscale.com/feature/androidbin" // what Android does not let a plain program see
)

// Report is what the app is told.
type Report struct {
	State  string   `json:"state"`            // starting, login, approve, finding, missing, ready, failed
	URL    string   `json:"url,omitempty"`    // where to let this tablet in
	QR     []string `json:"qr,omitempty"`     // the same, as rows of 0 and 1
	Server string   `json:"server,omitempty"` // Trove's name in the tailnet
	Why    string   `json:"why,omitempty"`
}

var said sync.Mutex

func say(r Report) {
	said.Lock()
	defer said.Unlock()
	line, _ := json.Marshal(r)
	fmt.Println(string(line))
}

func qr(text string) []string {
	code, err := qrcode.New(text, qrcode.Medium)
	if err != nil {
		return nil
	}
	code.DisableBorder = true
	var rows []string
	for _, row := range code.Bitmap() {
		line := make([]byte, len(row))
		for i, dark := range row {
			line[i] = '0'
			if dark {
				line[i] = '1'
			}
		}
		rows = append(rows, string(line))
	}
	return rows
}

func main() {
	dir := flag.String("dir", "", "where this tablet's key is kept")
	name := flag.String("name", "trove-tablet", "its name in the tailnet")
	listen := flag.String("listen", "127.0.0.1:8097", "where the app finds Trove")
	control := flag.String("control", "", "another control server (for tests)")
	direct := flag.String("direct", "", "Trove's address when no tailnet is needed (for tests)")
	verbose := flag.Bool("v", false, "log what Tailscale does")
	flag.Parse()
	if *dir == "" && *direct == "" {
		fmt.Fprintln(os.Stderr, "-dir is needed")
		os.Exit(2)
	}
	// Nothing about the tablet is sent to Tailscale's log server.
	envknob.SetNoLogsNoSupport()
	debug.SetMemoryLimit(96 << 20)

	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	way := newWay()
	listener, err := net.Listen("tcp", *listen)
	if err != nil {
		say(Report{State: "failed", Why: err.Error()})
		os.Exit(1)
	}
	server := &http.Server{Handler: way, ErrorLog: quiet, ReadHeaderTimeout: 30 * time.Second}
	go server.Serve(listener)

	changed := func() {}
	if *direct != "" {
		way.dial = (&net.Dialer{}).DialContext
		if err := way.found(*direct); err != nil {
			say(Report{State: "failed", Why: err.Error()})
			os.Exit(1)
		}
		say(Report{State: "ready", Server: *direct})
	} else {
		node := &tsnet.Server{Dir: *dir, Hostname: *name, ControlURL: *control, UserLogf: func(string, ...any) {}}
		if *verbose {
			node.Logf = func(format string, args ...any) { fmt.Fprintf(os.Stderr, format+"\n", args...) }
		}
		say(Report{State: "starting"})
		if err := node.Start(); err != nil {
			say(Report{State: "failed", Why: err.Error()})
			os.Exit(1)
		}
		defer node.Close()
		way.dial = node.Dial
		changed = func() {
			if monitor, ok := node.Sys().NetMon.GetOK(); ok {
				monitor.InjectEvent()
			}
		}
		go watch(ctx, node, way, *dir)
	}

	go func() {
		for orders := bufio.NewScanner(os.Stdin); orders.Scan(); {
			switch orders.Text() {
			case "net", "wake":
				changed()
				way.renew()
			case "sleep":
				way.renew()
			}
		}
		stop() // the app is gone
	}()
	<-ctx.Done()
}

// watch follows the sign-in to the tailnet, and looks for Trove once in.
func watch(ctx context.Context, node *tsnet.Server, way *Way, dir string) {
	client, err := node.LocalClient()
	if err != nil {
		say(Report{State: "failed", Why: err.Error()})
		return
	}
	var looking atomic.Bool
	for ctx.Err() == nil {
		bus, err := client.WatchIPNBus(ctx, ipn.NotifyInitialState|ipn.NotifyNoNetMap)
		if err != nil {
			time.Sleep(time.Second)
			continue
		}
		for {
			news, err := bus.Next()
			if err != nil {
				break
			}
			if news.ErrMessage != nil {
				say(Report{State: "failed", Why: *news.ErrMessage})
			}
			if news.BrowseToURL != nil && *news.BrowseToURL != "" {
				say(Report{State: "login", URL: *news.BrowseToURL, QR: qr(*news.BrowseToURL)})
			}
			if news.State == nil {
				continue
			}
			switch *news.State {
			case ipn.NeedsLogin:
				say(Report{State: "starting"})
				go client.StartLoginInteractive(ctx)
			case ipn.NeedsMachineAuth:
				say(Report{State: "approve"})
			case ipn.Running:
				if looking.CompareAndSwap(false, true) {
					go func() {
						defer looking.Store(false)
						way.search(ctx, client, dir)
					}()
				}
			}
		}
		bus.Close()
	}
}
