package mobile

import (
	"errors"
	"net/netip"
	"strings"

	"github.com/atipiu/piulink/packages/tunnel"
)

type AccessInvite struct {
	HostID  string
	HostKey string
	Secret  string
	Hints   string
}

func ParseAccessInvite(link string) (*AccessInvite, error) {
	prefix, fragment, ok := strings.Cut(link, "join#")
	_, err := tunnel.ServiceBase(prefix)
	if !ok || prefix == "" || err != nil {
		return nil, errors.New("invalid Host invitation")
	}
	parts := strings.SplitN(fragment, ".", 5)
	if (len(parts) != 2 && len(parts) != 5) || invitation.FindStringSubmatch(parts[0]+"."+parts[1]) == nil {
		return nil, errors.New("invalid invitation format")
	}
	i := &AccessInvite{HostID: parts[1]}
	if len(parts) == 2 {
		return i, nil
	}
	hints := strings.Split(parts[4], "~")
	if !validPin(parts[2]) || !validPin(parts[3]) || len(parts[4]) > 192 || len(hints) > 4 {
		return nil, errors.New("invalid device invitation")
	}
	if parts[4] != "" {
		overlay := netip.MustParsePrefix("100.64.0.0/10")
		for _, h := range hints {
			ip, err := netip.ParseAddr(h)
			if err != nil || ip.Zone() != "" || ip.Is4In6() || !(ip.IsPrivate() || overlay.Contains(ip)) {
				return nil, errors.New("invalid local address hint")
			}
		}
	}
	i.HostKey, i.Secret, i.Hints = parts[2], parts[3], parts[4]
	return i, nil
}
