package main

import (
	"bytes"
	"io"
	"net"
	"os"
	"sync/atomic"
	"testing"
	"time"

	"tailscale.com/client/tailscale/apitype"
	"tailscale.com/ipn/ipnstate"
	"tailscale.com/tailcfg"
	"tailscale.com/types/views"
)

func pair(t *testing.T) (client, server net.Conn) {
	t.Helper()
	listener, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	client, err = net.Dial("tcp", listener.Addr().String())
	if err != nil {
		t.Fatal(err)
	}
	server, err = listener.Accept()
	if err != nil {
		t.Fatal(err)
	}
	server.SetDeadline(time.Now().Add(10 * time.Second))
	return client, server
}

func bridged(t *testing.T) (local *os.File, far net.Conn) {
	t.Helper()
	near, far := pair(t)
	fd, err := bridge(near)
	if err != nil {
		t.Fatal(err)
	}
	return os.NewFile(uintptr(fd), "c side"), far
}

func TestBridgeBringsAllBytesBeforeTheEnd(t *testing.T) {
	local, far := bridged(t)
	data := bytes.Repeat([]byte("0123456789abcdef"), 1<<16)
	go func() {
		far.Write(data)
		far.Close()
	}()
	if got, err := io.ReadAll(local); err != nil || !bytes.Equal(got, data) {
		t.Fatalf("got %d bytes, %v", len(got), err)
	}

	local2, far2 := bridged(t)
	go func() {
		local2.Write(data)
		local2.Close()
	}()
	if got, err := io.ReadAll(far2); err != nil || !bytes.Equal(got, data) {
		t.Fatalf("got %d bytes, %v", len(got), err)
	}
}

func TestALongSleepEndsTheConnections(t *testing.T) {
	local, far := bridged(t)
	endConns()
	if n, err := local.Read(make([]byte, 1)); n != 0 || err != io.EOF {
		t.Fatalf("local: %d, %v", n, err)
	}
	if n, err := far.Read(make([]byte, 1)); n != 0 || err == nil {
		t.Fatalf("far: %d, %v", n, err)
	}
	openConns.Range(func(_, _ any) bool {
		t.Fatal("a connection is left")
		return false
	})
}

func TestAConnectionAfterTheSleepStays(t *testing.T) {
	old, _ := bridged(t)
	ends := openEnds()
	local, far := bridged(t)
	for _, end := range ends {
		end()
	}
	if n, err := old.Read(make([]byte, 1)); n != 0 || err != io.EOF {
		t.Fatalf("old: %d, %v", n, err)
	}
	go far.Write([]byte("x"))
	if _, err := io.ReadFull(local, make([]byte, 1)); err != nil {
		t.Fatal(err)
	}
	endConns()
}

func TestADeviceThatIsTakenOffTheListLosesItsConnection(t *testing.T) {
	near, far := net.Pipe()
	var permitted atomic.Bool
	permitted.Store(true)
	conn := guarded(near, 5*time.Millisecond, permitted.Load)
	t.Cleanup(func() { conn.Close() })
	time.Sleep(20 * time.Millisecond)
	go conn.Write([]byte("x"))
	if _, err := far.Read(make([]byte, 1)); err != nil {
		t.Fatal(err)
	}
	permitted.Store(false)
	far.SetReadDeadline(time.Now().Add(5 * time.Second))
	if _, err := far.Read(make([]byte, 1)); err != io.EOF {
		t.Fatalf("still open: %v", err)
	}
}

func TestOnlyTheDevicesOfTheUserComeIn(t *testing.T) {
	tags := views.SliceOf([]string{"tag:server"})
	who := func(user tailcfg.UserID, tags ...string) *apitype.WhoIsResponse {
		return &apitype.WhoIsResponse{Node: &tailcfg.Node{User: user, Tags: tags}}
	}
	me := &ipnstate.PeerStatus{UserID: 7}
	for _, c := range []struct {
		name string
		who  *apitype.WhoIsResponse
		self *ipnstate.PeerStatus
		want bool
	}{
		{"the same user", who(7), me, true},
		{"another user", who(8), me, false},
		{"a node with tags", who(7, "tag:server"), me, false},
		{"no answer", nil, me, false},
		{"no node", &apitype.WhoIsResponse{}, me, false},
		{"not logged in", who(7), nil, false},
		{"no user", who(0), &ipnstate.PeerStatus{}, false},
		{"a phone with tags", who(7), &ipnstate.PeerStatus{UserID: 7, Tags: &tags}, false},
	} {
		if got := allowed(c.who, c.self); got != c.want {
			t.Errorf("%s: %v", c.name, got)
		}
	}
}
