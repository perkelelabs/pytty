// The app as a device of a tailnet: tsnet of Tailscale as a C archive (tailnet.h).
//
// It is not libtailscale, because that has no login page, no logout and no identity of a caller
// without a server on a TCP port, which every other app on the phone can reach.
package main

/*
#include <stdlib.h>
#include "tailnet.h"

typedef const char text; // Go has no const

static void call_changed(tailnet_changed_fn f) { f(); }
static void call_accept(tailnet_accept_fn f, int fd, char *address, char *name, char *id) {
	f(fd, address, name, id);
}
static int call_allowed(tailnet_allowed_fn f, char *name, char *id, int again) { return f(name, id, again); }
*/
import "C"

import (
	"context"
	"crypto/rand"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"os"
	"reflect"
	"runtime/debug"
	"strings"
	"sync"
	"syscall"
	"time"
	"unsafe"

	"tailscale.com/client/local"
	"tailscale.com/client/tailscale/apitype"
	"tailscale.com/envknob"
	"tailscale.com/ipn"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/net/netmon"
	"tailscale.com/net/socks5"
	"tailscale.com/tailcfg"
	"tailscale.com/tsnet"
)

func main() {}

type device struct {
	Name     string `json:"name"`
	FullName string `json:"full_name"`
	ID       string `json:"id"`
	Address  string `json:"address"`
	Online   bool   `json:"online"`
	Mine     bool   `json:"mine"`
	OS       string `json:"os"`
}

type status struct {
	State    string   `json:"state"`
	LoginURL string   `json:"login_url"`
	Error    string   `json:"error"`
	Name     string   `json:"name"`
	Address  string   `json:"address"`
	Login    string   `json:"login"`
	Devices  []device `json:"devices"`
}

var (
	once    sync.Once
	server  *tsnet.Server
	client  *local.Client
	started = make(chan struct{}) // closed when client is set
	changed C.tailnet_changed_fn

	mu      sync.Mutex
	current = status{State: "NoState", Devices: []device{}}
)

var errNotStarted = errors.New("not connected to the tailnet")

func goString(text *C.text) string { return C.GoString((*C.char)(text)) }

func update(f func(*status)) {
	mu.Lock()
	before := current
	f(&current)
	same := reflect.DeepEqual(before, current)
	mu.Unlock()
	if !same {
		C.call_changed(changed)
	}
}

func fail(err error) {
	if err != nil {
		update(func(s *status) { s.Error = err.Error() })
	}
}

//export tailnet_start
func tailnet_start(dir, name, control, logFile *C.text, onChange C.tailnet_changed_fn) {
	once.Do(func() {
		debug.SetMemoryLimit(40 << 20)
		debug.SetGCPercent(50)
		changed = onChange
		// Nothing goes to the log server of Tailscale.
		envknob.SetNoLogsNoSupport()
		server = &tsnet.Server{Dir: goString(dir), Hostname: goString(name), ControlURL: goString(control)}
		logs := io.Discard
		if path := goString(logFile); path != "" {
			if file, err := os.Create(path); err == nil {
				logs = file
			}
		}
		logger := log.New(logs, "", log.LstdFlags|log.Lmicroseconds)
		log.SetOutput(logs)
		server.Logf, server.UserLogf = logger.Printf, logger.Printf
		go run()
	})
}

func run() {
	if err := server.Start(); err != nil {
		fail(err)
		return
	}
	var err error
	if client, err = server.LocalClient(); err != nil {
		fail(err)
		return
	}
	close(started)
	for {
		fail(watch())
		time.Sleep(time.Second)
	}
}

// watch follows the state until the connection to the backend ends.
func watch() error {
	watcher, err := client.WatchIPNBus(context.Background(), ipn.NotifyInitialState|ipn.NotifyPeerChanges|ipn.NotifyPeerPatches)
	if err != nil {
		return err
	}
	defer watcher.Close()
	news := make(chan struct{}, 1)
	defer close(news)
	go func() {
		for range news {
			ctx, cancel := context.WithTimeout(context.Background(), 10*time.Second)
			st, err := client.Status(ctx)
			cancel()
			if err == nil {
				var next status
				next.show(st)
				update(func(s *status) { *s = next })
			}
			// A large tailnet sends many small changes.
			time.Sleep(200 * time.Millisecond)
		}
	}()
	for {
		n, err := watcher.Next()
		if err != nil {
			return err
		}
		if n.ErrMessage != nil {
			fail(errors.New(*n.ErrMessage))
		}
		select {
		case news <- struct{}{}:
		default:
		}
	}
}

func (s *status) show(st *ipnstate.Status) {
	*s = status{State: st.BackendState, LoginURL: st.AuthURL, Devices: []device{}}
	if st.Self == nil || st.BackendState != ipn.Running.String() {
		return
	}
	s.Name = short(st.Self)
	s.Address = first(st.Self)
	s.Login = st.User[st.Self.UserID].LoginName
	for _, key := range st.Peers() {
		peer := st.Peer[key]
		s.Devices = append(s.Devices, device{
			Name: short(peer), FullName: peer.DNSName, ID: string(peer.ID),
			Address: first(peer), Online: peer.Online, OS: peer.OS,
			Mine: peer.UserID == st.Self.UserID && !peer.IsTagged(),
		})
	}
}

// short is the name in the tailnet up to the first dot.
func short(peer *ipnstate.PeerStatus) string {
	name, _, _ := strings.Cut(peer.DNSName, ".")
	if name == "" {
		return peer.HostName
	}
	return name
}

func first(peer *ipnstate.PeerStatus) string {
	if len(peer.TailscaleIPs) == 0 {
		return ""
	}
	return peer.TailscaleIPs[0].String()
}

//export tailnet_status
func tailnet_status() *C.char {
	mu.Lock()
	defer mu.Unlock()
	text, _ := json.Marshal(current)
	return C.CString(string(text))
}

// with runs f on a goroutine as soon as the backend is there.
func with(f func(context.Context) error) {
	go func() {
		<-started
		ctx, cancel := context.WithTimeout(context.Background(), 30*time.Second)
		defer cancel()
		fail(f(ctx))
	}()
}

//export tailnet_login
func tailnet_login() {
	with(func(ctx context.Context) error { return client.StartLoginInteractive(ctx) })
}

//export tailnet_logout
func tailnet_logout() {
	endConns()
	with(func(ctx context.Context) error { return client.Logout(ctx) })
}

//export tailnet_set_name
func tailnet_set_name(name *C.text) {
	hostname := goString(name)
	with(func(ctx context.Context) error {
		_, err := client.EditPrefs(ctx, &ipn.MaskedPrefs{Prefs: ipn.Prefs{Hostname: hostname}, HostnameSet: true})
		return err
	})
}

//export tailnet_wake
func tailnet_wake(sleptLong C.int) {
	var old []func()
	if sleptLong != 0 {
		// The other side gave them up, or waits long before it sends again. Nothing else tells that
		// before a long timeout. Those that start from now on stay.
		old = openEnds()
	}
	proxy.reopen()
	with(func(context.Context) error {
		// First: the core connects again at once, and iOS can have ended the socket below. A lost
		// first packet costs a second.
		rebindNow()
		for _, end := range old {
			end()
		}
		return nil
	})
}

//export tailnet_network
func tailnet_network(name *C.text) {
	netmon.UpdateLastKnownDefaultRouteInterface(goString(name))
	rebind()
}

func rebind() {
	with(func(context.Context) error {
		rebindNow()
		return nil
	})
}

func rebindNow() {
	server.Sys().NetMon.Get().InjectEvent()
	magic := server.Sys().MagicSock.Get()
	magic.Rebind()
	magic.ReSTUN("wake")
}

//export tailnet_dial
func tailnet_dial(address *C.text, timeoutMS C.int, reason **C.char) C.int {
	fd, err := dial(goString(address), time.Duration(timeoutMS)*time.Millisecond)
	if err != nil {
		if reason != nil {
			*reason = C.CString(err.Error())
		}
		// The network stack of tsnet has no error value for it.
		if strings.Contains(err.Error(), "connection was refused") || errors.Is(err, syscall.ECONNREFUSED) {
			return -C.int(syscall.ECONNREFUSED)
		}
		return -1
	}
	return C.int(fd)
}

func dial(address string, timeout time.Duration) (int, error) {
	ctx, cancel := context.WithTimeout(context.Background(), timeout)
	defer cancel()
	select {
	case <-started:
	case <-ctx.Done():
		return -1, errNotStarted
	}
	if err := joined(ctx); err != nil {
		return -1, err
	}
	conn, err := server.Dial(ctx, "tcp", address)
	if err != nil {
		return -1, err
	}
	return bridge(conn)
}

// joined waits until the start is over, but not for the user: a login can take minutes. tsnet itself
// refuses a connection in the first moment.
func joined(ctx context.Context) error {
	for {
		mu.Lock()
		state, url := current.State, current.LoginURL
		mu.Unlock()
		if state == ipn.Running.String() {
			return nil
		}
		if url != "" || state == ipn.NeedsMachineAuth.String() || state == ipn.Stopped.String() {
			return errNotStarted
		}
		select {
		case <-time.After(50 * time.Millisecond):
		case <-ctx.Done():
			return errNotStarted
		}
	}
}

// openConns has a pointer to the function that ends each connection of bridge.
var openConns sync.Map

// openEnds gives the functions that end the connections that are open now.
func openEnds() (ends []func()) {
	openConns.Range(func(end, _ any) bool {
		ends = append(ends, *end.(*func()))
		return true
	})
	return ends
}

func endConns() {
	for _, end := range openEnds() {
		end()
	}
}

// bridge gives the C side a socket for conn. The end of one side ends the other.
func bridge(conn net.Conn) (int, error) {
	fds, err := syscall.Socketpair(syscall.AF_UNIX, syscall.SOCK_STREAM, 0)
	if err != nil {
		conn.Close()
		return -1, err
	}
	syscall.CloseOnExec(fds[0])
	syscall.CloseOnExec(fds[1])
	// Non-blocking, so that the runtime waits for it without a thread.
	if err := syscall.SetNonblock(fds[1], true); err != nil {
		conn.Close()
		syscall.Close(fds[0])
		syscall.Close(fds[1])
		return -1, err
	}
	local := os.NewFile(uintptr(fds[1]), "tailnet")
	var end func()
	end = sync.OnceFunc(func() {
		openConns.Delete(&end)
		conn.Close()
		local.Close()
	})
	openConns.Store(&end, nil)
	pipe := func(to io.Writer, from io.Reader) {
		defer end()
		buffer := make([]byte, 32<<10)
		// Not io.Copy, which can choose a path of its own for a file.
		for {
			n, err := from.Read(buffer)
			if n > 0 {
				if _, err := to.Write(buffer[:n]); err != nil {
					return
				}
			}
			if err != nil {
				return
			}
		}
	}
	go pipe(local, conn)
	go pipe(conn, local)
	return fds[0], nil
}

//export tailnet_listen
func tailnet_listen(port C.uint16_t, permits C.tailnet_allowed_fn, accept C.tailnet_accept_fn) {
	go func() {
		<-started
		listener, err := server.Listen("tcp", fmt.Sprintf(":%d", uint16(port)))
		if err != nil {
			fail(err)
			return
		}
		for {
			conn, err := listener.Accept()
			if err != nil {
				return
			}
			go serve(conn, permits, accept)
		}
	}()
}

func serve(conn net.Conn, permits C.tailnet_allowed_fn, accept C.tailnet_accept_fn) {
	address := conn.RemoteAddr().String()
	ctx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
	defer cancel()
	who, err := client.WhoIs(ctx, address)
	if err != nil {
		conn.Close()
		return
	}
	st, err := client.StatusWithoutPeers(ctx)
	if err != nil || !allowed(who, st.Self) {
		conn.Close()
		return
	}
	permitted := func(again C.int) bool {
		name, id := C.CString(who.Node.Name), C.CString(string(who.Node.StableID))
		defer C.free(unsafe.Pointer(name))
		defer C.free(unsafe.Pointer(id))
		return C.call_allowed(permits, name, id, again) != 0
	}
	if !permitted(0) {
		conn.Close()
		return
	}
	fd, err := bridge(guarded(conn, 20*time.Second, func() bool { return permitted(1) }))
	if err != nil {
		return
	}
	texts := [3]*C.char{C.CString(address), C.CString(who.Node.Name), C.CString(string(who.Node.StableID))}
	C.call_accept(accept, C.int(fd), texts[0], texts[1], texts[2])
	for _, text := range texts {
		C.free(unsafe.Pointer(text))
	}
}

// watched ends itself when its device is not permitted any more.
type watched struct {
	net.Conn
	end func()
}

func (w watched) Close() error {
	w.end()
	return w.Conn.Close()
}

func guarded(conn net.Conn, every time.Duration, permitted func() bool) net.Conn {
	ctx, end := context.WithCancel(context.Background())
	go func() {
		ticks := time.NewTicker(every)
		defer ticks.Stop()
		for {
			select {
			case <-ctx.Done():
				return
			case <-ticks.C:
				if !permitted() {
					conn.Close()
					return
				}
			}
		}
	}()
	return watched{conn, end}
}

// allowed: a device of the same user. A node with tags belongs to no user.
func allowed(who *apitype.WhoIsResponse, self *ipnstate.PeerStatus) bool {
	return who != nil && who.Node != nil && self != nil && !who.Node.IsTagged() && !self.IsTagged() &&
		who.Node.User != tailcfg.UserID(0) && who.Node.User == self.UserID
}

// proxyServer is a SOCKS5 server on the phone for the parts of iOS that cannot use a socket of ours.
// Every app can reach the port, so it has a password.
type proxyServer struct {
	mu       sync.Mutex
	listener net.Listener
	port     int
	password string
}

var proxy proxyServer

func (p *proxyServer) open() error {
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.listener != nil {
		return nil
	}
	if p.password == "" {
		p.password = rand.Text()
	}
	listener, err := net.Listen("tcp", fmt.Sprintf("127.0.0.1:%d", p.port))
	if err != nil {
		return err
	}
	p.listener, p.port = listener, listener.Addr().(*net.TCPAddr).Port
	socks := &socks5.Server{Logf: server.Logf, Dialer: server.Dial, Username: "pytty", Password: p.password}
	go socks.Serve(listener)
	return nil
}

// reopen: iOS ends the listener of an app that sleeps.
func (p *proxyServer) reopen() {
	p.mu.Lock()
	listener := p.listener
	p.listener = nil
	p.mu.Unlock()
	if listener != nil {
		listener.Close()
		fail(p.open())
	}
}

//export tailnet_proxy
func tailnet_proxy(password **C.char) C.int {
	select {
	case <-started:
	default:
		return 0
	}
	if err := proxy.open(); err != nil {
		fail(err)
		return 0
	}
	*password = C.CString(proxy.password)
	return C.int(proxy.port)
}
