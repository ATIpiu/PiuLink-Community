package main

import (
	"bytes"
	"encoding/binary"
	"errors"
	"net"
	"time"
)

const (
	maxSTUNPeers         = 8192
	stunPerIPLimit       = 180
	stunEvictScanBudget  = 64
)

func allowSTUNPeer(counts map[string]int, ipKey string) bool {
	c, seen := counts[ipKey]
	if seen {
		return c < stunPerIPLimit
	}
	if len(counts) >= maxSTUNPeers {
		// Evict a single-packet (likely spoofed) entry, or the lowest-count entry
		// in a bounded random sample, so legitimate new peers are not globally
		// dropped while keeping memory strictly bounded by maxSTUNPeers.
		evictKey := ""
		evictCount := 0
		scanned := 0
		for k, v := range counts {
			if v <= 1 {
				delete(counts, k)
				return true
			}
			if evictKey == "" || v < evictCount {
				evictKey = k
				evictCount = v
			}
			scanned++
			if scanned >= stunEvictScanBudget {
				break
			}
		}
		if evictKey == "" {
			return false
		}
		delete(counts, evictKey)
	}
	return true
}

// A Binding-only dual-stack STUN responder. No allocations, permissions or TURN channels.
func serveSTUN(conn *net.UDPConn) {
	var buf [2048]byte
	cookie := []byte{0x21, 0x12, 0xa4, 0x42}
	counts := map[string]int{}
	next := time.Now().Add(time.Second)
	for {
		n, peer, err := conn.ReadFromUDP(buf[:])
		if err != nil {
			if errors.Is(err, net.ErrClosed) {
				return
			}
			time.Sleep(5 * time.Millisecond)
			continue
		}
		if n < 20 || n >= len(buf) || n%4 != 0 || binary.BigEndian.Uint16(buf[:2]) != 1 || int(binary.BigEndian.Uint16(buf[2:4])) != n-20 || !bytes.Equal(buf[4:8], cookie) {
			continue
		}
		now := time.Now()
		if now.After(next) {
			clear(counts)
			next = now.Add(time.Second)
		}
		ipKey := normalizePeerKey(peer.IP.String())
		if !allowSTUNPeer(counts, ipKey) {
			continue
		}
		var out [44]byte
		copy(out[:20], buf[:20])
		binary.BigEndian.PutUint16(out[:2], 0x0101)
		binary.BigEndian.PutUint16(out[20:22], 0x0020)
		binary.BigEndian.PutUint16(out[26:28], uint16(peer.Port)^0x2112)
		if v4 := peer.IP.To4(); v4 != nil {
			counts[ipKey]++
			binary.BigEndian.PutUint16(out[2:4], 12)
			binary.BigEndian.PutUint16(out[22:24], 8)
			out[25] = 0x01
			for i := 0; i < 4; i++ {
				out[28+i] = v4[i] ^ cookie[i]
			}
			conn.WriteToUDP(out[:32], peer)
		} else if v6 := peer.IP.To16(); v6 != nil {
			counts[ipKey]++
			binary.BigEndian.PutUint16(out[2:4], 24)
			binary.BigEndian.PutUint16(out[22:24], 20)
			out[25] = 0x02
			for i := 0; i < 4; i++ {
				out[28+i] = v6[i] ^ cookie[i]
			}
			for i := 0; i < 12; i++ {
				out[32+i] = v6[4+i] ^ buf[8+i]
			}
			conn.WriteToUDP(out[:44], peer)
		}
	}
}
