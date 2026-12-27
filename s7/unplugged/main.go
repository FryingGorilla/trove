// unplugged shows a large warning with the battery level while the charger is
// disconnected. It draws straight to the framebuffer, on its own virtual
// terminal in graphics mode. Run as root.
//
// -preview FILE renders the screen to a PNG instead, on any machine.
package main

import (
	"flag"
	"fmt"
	"image"
	"image/color"
	"image/png"
	"log"
	"os"
	"os/signal"
	"strconv"
	"strings"
	"syscall"
	"time"
	"unsafe"
)

const (
	power     = "/sys/class/power_supply/"
	backlight = "/sys/class/backlight/panel/"
	warningVT = 8

	fbGetVar  = 0x4600
	fbPan     = 0x4606
	fbBlank   = 0x4611
	vtState   = 0x5603
	vtSwitch  = 0x5606
	vtWait    = 0x5607
	kdSetMode = 0x4B3A
	kdText    = 0
	kdGraphic = 1
)

// 5x7 glyphs for the only characters the screen needs.
var font = map[rune][7]string{
	'0': {" ### ", "#   #", "#  ##", "# # #", "##  #", "#   #", " ### "},
	'1': {"  #  ", " ##  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "},
	'2': {" ### ", "#   #", "    #", "   # ", "  #  ", " #   ", "#####"},
	'3': {"#####", "   # ", "  #  ", "   # ", "    #", "#   #", " ### "},
	'4': {"   # ", "  ## ", " # # ", "#  # ", "#####", "   # ", "   # "},
	'5': {"#####", "#    ", "#### ", "    #", "    #", "#   #", " ### "},
	'6': {"  ## ", " #   ", "#    ", "#### ", "#   #", "#   #", " ### "},
	'7': {"#####", "    #", "   # ", "  #  ", " #   ", " #   ", " #   "},
	'8': {" ### ", "#   #", "#   #", " ### ", "#   #", "#   #", " ### "},
	'9': {" ### ", "#   #", "#   #", " ####", "    #", "   # ", " ##  "},
	'%': {"##   ", "##  #", "   # ", "  #  ", " #   ", "#  ##", "   ##"},
	'U': {"#   #", "#   #", "#   #", "#   #", "#   #", "#   #", " ### "},
	'N': {"#   #", "#   #", "##  #", "# # #", "#  ##", "#   #", "#   #"},
	'P': {"#### ", "#   #", "#   #", "#### ", "#    ", "#    ", "#    "},
	'L': {"#    ", "#    ", "#    ", "#    ", "#    ", "#    ", "#####"},
	'G': {" ### ", "#   #", "#    ", "# ###", "#   #", "#   #", " ### "},
	'E': {"#####", "#    ", "#    ", "#### ", "#    ", "#    ", "#####"},
	'D': {"#### ", "#   #", "#   #", "#   #", "#   #", "#   #", "#### "},
	'M': {"#   #", "## ##", "# # #", "# # #", "#   #", "#   #", "#   #"},
	'I': {" ### ", "  #  ", "  #  ", "  #  ", "  #  ", "  #  ", " ### "},
	' ': {},
}

var (
	red   = color.RGBA{255, 40, 40, 255}
	white = color.RGBA{255, 255, 255, 255}
)

// render draws the warning. shift moves it around so it does not burn into the
// AMOLED panel.
func render(w, h int, level string, shift int) *image.RGBA {
	img := image.NewRGBA(image.Rect(0, 0, w, h))
	for i := 3; i < len(img.Pix); i += 4 {
		img.Pix[i] = 255
	}
	dx := (shift%5 - 2) * w / 100
	y := h/2 - w*38/100 + (shift%7-3)*h/60
	line := func(text string, maxScale int, c color.RGBA) {
		cols := len(text)*6 - 1
		s := min(maxScale, (w-w/20)/cols)
		x := (w-cols*s)/2 + dx
		for _, r := range text {
			for row, bits := range font[r] {
				for col, bit := range bits {
					if bit != '#' {
						continue
					}
					for py := y + row*s; py < y+(row+1)*s; py++ {
						for px := x + col*s; px < x+(col+1)*s; px++ {
							img.SetRGBA(px, py, c)
						}
					}
				}
			}
			x += 6 * s
		}
		y += 7*s + w/8
	}
	line("UNPLUGGED", w/55, red)
	line(level+"%", w/22, white)
	line("PLUG ME IN", w/75, red)
	return img
}

func read(path string) string {
	b, _ := os.ReadFile(path)
	return strings.TrimSpace(string(b))
}

func plugged() bool {
	for _, source := range []string{"ac", "usb", "wireless"} {
		if read(power+source+"/online") == "1" {
			return true
		}
	}
	return false
}

func ioctl(f *os.File, request, arg uintptr) error {
	if _, _, errno := syscall.Syscall(syscall.SYS_IOCTL, f.Fd(), request, arg); errno != 0 {
		return errno
	}
	return nil
}

type screen struct {
	fb     *os.File
	mem    []byte
	info   [40]uint32 // struct fb_var_screeninfo
	stride int
}

func openScreen() (*screen, error) {
	fb, err := os.OpenFile("/dev/fb0", os.O_RDWR, 0)
	if err != nil {
		return nil, err
	}
	s := &screen{fb: fb}
	if err := ioctl(fb, fbGetVar, uintptr(unsafe.Pointer(&s.info))); err != nil {
		return nil, fmt.Errorf("screen info: %w", err)
	}
	s.stride, err = strconv.Atoi(read("/sys/class/graphics/fb0/stride"))
	if err != nil {
		return nil, fmt.Errorf("stride: %w", err)
	}
	s.mem, err = syscall.Mmap(int(fb.Fd()), 0, s.stride*int(s.info[1]),
		syscall.PROT_READ|syscall.PROT_WRITE, syscall.MAP_SHARED)
	if err != nil {
		return nil, fmt.Errorf("mmap: %w", err)
	}
	return s, nil
}

// show converts the image to the panel's pixel format and pushes it out.
func (s *screen) show(img *image.RGBA) error {
	bytes := int(s.info[6]) / 8
	red, redLen := s.info[8], s.info[9]
	green, greenLen := s.info[11], s.info[12]
	blue, blueLen := s.info[14], s.info[15]
	var alpha uint32
	if s.info[18] > 0 {
		alpha = (1<<s.info[18] - 1) << s.info[17]
	}
	for y := 0; y < int(s.info[1]); y++ {
		src := img.Pix[y*img.Stride:]
		dst := s.mem[y*s.stride:]
		for x := 0; x < int(s.info[0]); x++ {
			v := alpha |
				uint32(src[4*x])>>(8-redLen)<<red |
				uint32(src[4*x+1])>>(8-greenLen)<<green |
				uint32(src[4*x+2])>>(8-blueLen)<<blue
			for b := 0; b < bytes; b++ {
				dst[x*bytes+b] = byte(v >> (8 * b))
			}
		}
	}
	s.info[4], s.info[5] = 0, 0 // show the start of the buffer
	return ioctl(s.fb, fbPan, uintptr(unsafe.Pointer(&s.info)))
}

// clear blacks out the screen. The panel keeps the last frame and this kernel
// has no text console to repaint it. Black pixels are off on AMOLED.
func (s *screen) clear() {
	black := image.NewRGBA(image.Rect(0, 0, int(s.info[0]), int(s.info[1])))
	if err := s.show(black); err != nil {
		log.Print("clear: ", err)
	}
}

type warning struct {
	screen     *screen
	console    *os.File
	tty        *os.File
	previousVT uintptr
	brightness string
}

func (w *warning) start() error {
	var state [3]uint16 // struct vt_stat
	if err := ioctl(w.console, vtState, uintptr(unsafe.Pointer(&state))); err != nil {
		return err
	}
	w.previousVT = uintptr(state[0])
	if err := ioctl(w.console, vtSwitch, warningVT); err != nil {
		return err
	}
	if err := ioctl(w.console, vtWait, warningVT); err != nil {
		return err
	}
	if err := ioctl(w.tty, kdSetMode, kdGraphic); err != nil {
		return err
	}
	w.brightness = read(backlight + "brightness")
	limit, err := strconv.Atoi(read(backlight + "max_brightness"))
	if err == nil {
		err = os.WriteFile(backlight+"brightness", []byte(strconv.Itoa(limit*7/10)), 0o644)
	}
	if err != nil {
		log.Print("brightness: ", err)
	}
	return nil
}

func (w *warning) stop() {
	w.screen.clear()
	if err := ioctl(w.tty, kdSetMode, kdText); err != nil {
		log.Print("text mode: ", err)
	}
	if w.previousVT != 0 {
		if err := ioctl(w.console, vtSwitch, w.previousVT); err != nil {
			log.Print("switch back: ", err)
		}
	}
	if w.brightness != "" {
		if err := os.WriteFile(backlight+"brightness", []byte(w.brightness), 0o644); err != nil {
			log.Print("brightness: ", err)
		}
	}
}

func run() error {
	s, err := openScreen()
	if err != nil {
		return err
	}
	console, err := os.OpenFile("/dev/tty0", os.O_RDWR, 0)
	if err != nil {
		return err
	}
	tty, err := os.OpenFile(fmt.Sprintf("/dev/tty%d", warningVT), os.O_RDWR, 0)
	if err != nil {
		return err
	}
	w := &warning{screen: s, console: console, tty: tty}

	quit := make(chan os.Signal, 1)
	signal.Notify(quit, syscall.SIGTERM, syscall.SIGINT)
	tick := time.NewTicker(2 * time.Second)
	showing := false
	if plugged() {
		s.clear() // whatever an earlier run or the boot left behind
	}
	for {
		switch {
		case plugged():
			if showing {
				log.Print("plugged in")
				w.stop()
				showing = false
			}
		default:
			if !showing {
				log.Print("unplugged")
				if err := w.start(); err != nil {
					w.stop()
					return err
				}
				showing = true
			}
			// Unblank and redraw each time, in case something else drew
			if err := ioctl(s.fb, fbBlank, 0); err != nil {
				log.Print("unblank: ", err)
			}
			img := render(int(s.info[0]), int(s.info[1]),
				read(power+"battery/capacity"), int(time.Now().Unix()/60))
			if err := s.show(img); err != nil {
				log.Print("draw: ", err)
			}
		}
		select {
		case <-quit:
			if showing {
				w.stop()
			}
			return nil
		case <-tick.C:
		}
	}
}

func main() {
	preview := flag.String("preview", "", "write the screen to this PNG and exit")
	level := flag.String("level", "57", "battery level for -preview")
	flag.Parse()
	if *preview != "" {
		f, err := os.Create(*preview)
		if err != nil {
			log.Fatal(err)
		}
		if err := png.Encode(f, render(1440, 2560, *level, 2)); err != nil {
			log.Fatal(err)
		}
		if err := f.Close(); err != nil {
			log.Fatal(err)
		}
		return
	}
	if err := run(); err != nil {
		log.Fatal(err)
	}
}
