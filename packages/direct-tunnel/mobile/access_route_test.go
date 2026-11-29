package mobile

import (
	"net"
	"testing"
)

func TestSameApprovalSubnet(t *testing.T) {
	addr := func(ip string, bits int) net.Addr {
		return &net.IPNet{IP: net.ParseIP(ip).To4(), Mask: net.CIDRMask(bits, 32)}
	}
	for _, tc := range []struct {
		source, target string
		iface          net.Addr
		want           bool
	}{
		{"192.168.1.37", "192.168.1.8", addr("192.168.1.37", 24), true},
		{"192.168.1.37", "192.168.1.200", addr("192.168.1.37", 25), false},
		{"192.168.1.37", "192.168.1.8", addr("192.168.1.42", 24), false},
		{"192.168.1.37", "192.0.2.8", addr("192.168.1.37", 16), false},
		{"192.168.1.37", "192.168.1.8", addr("192.168.1.37", 0), false},
		{"::1", "::1", addr("192.168.1.37", 24), false},
	} {
		if got := sameApprovalSubnet(net.ParseIP(tc.source), net.ParseIP(tc.target), []net.Addr{tc.iface}); got != tc.want {
			t.Errorf("%s -> %s via %v: got %v, want %v", tc.source, tc.target, tc.iface, got, tc.want)
		}
	}
}
