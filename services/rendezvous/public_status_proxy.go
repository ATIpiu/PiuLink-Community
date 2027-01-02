package main

import (
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strings"
	"sync"
	"time"
)

const (
	publicStatusHostTTL      = 35 * time.Second
	maxIdentityResponseBytes = 16 * 1024
	maxStatusProxyHostsPerIP = 64
)

type statusRequestKey struct{}

type statusRequest struct {
	room string
	host *hostPoll
}

// The legacy rendezvous still authenticates registrations and owns all rooms,
// invitations and ICE exchanges. This proxy adds only short-lived Host status.
func publicStatusProxy(upstream *url.URL, now func() time.Time) http.Handler {
	var mu sync.Mutex
	var nextSeq uint64
	hosts := make(map[string]hostPoll)
	proxy := &httputil.ReverseProxy{
		Rewrite: func(request *httputil.ProxyRequest) { request.SetURL(upstream) },
		ModifyResponse: func(response *http.Response) error {
			request, _ := response.Request.Context().Value(statusRequestKey{}).(statusRequest)
			if request.room == "" {
				return nil
			}
			if request.host != nil {
				if response.StatusCode != http.StatusOK && response.StatusCode != http.StatusNoContent {
					return nil
				}
				mu.Lock()
				defer mu.Unlock()
				current := now()
				for room, entry := range hosts {
					if !current.Before(entry.until) {
						delete(hosts, room)
					}
				}
				if existing, ok := hosts[request.room]; ok && existing.seq > request.host.seq {
					return nil
				}
				// Accepted long polls renew the full TTL on completion.
				request.host.until = current.Add(publicStatusHostTTL)
				{
					if _, exists := hosts[request.room]; !exists {
						reqPeerKey := normalizePeerKey(request.host.peer)
						peerCount := 0
						for _, entry := range hosts {
							if normalizePeerKey(entry.peer) == reqPeerKey {
								peerCount++
							}
						}
						if peerCount >= maxStatusProxyHostsPerIP {
							return nil
						}
						if len(hosts) >= maxRooms {
							return nil
						}
					}
					hosts[request.room] = *request.host
				}
				return nil
			}
			if response.StatusCode != http.StatusOK {
				return nil
			}
			mu.Lock()
			host := hosts[request.room]
			mu.Unlock()
			if host.publicDirect == "" || !now().Before(host.until) {
				return nil
			}
			body, err := io.ReadAll(io.LimitReader(response.Body, maxIdentityResponseBytes+1))
			response.Body.Close()
			if err != nil {
				return err
			}
			if len(body) > maxIdentityResponseBytes {
				return io.ErrUnexpectedEOF
			}
			var identity map[string]json.RawMessage
			var cert string
			if json.Unmarshal(body, &identity) == nil &&
				json.Unmarshal(identity["cert"], &cert) == nil && cert == host.cert && validCert(cert) {
				if encoded, err := json.Marshal(host.publicDirect); err == nil {
					identity["publicDirect"] = json.RawMessage(encoded)
					if out, err := json.Marshal(identity); err == nil {
						body = out
						response.Header.Del("Content-Length")
						response.ContentLength = int64(len(body))
					}
				}
			}
			response.Body = io.NopCloser(bytes.NewReader(body))
			return nil
		},
	}
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Method != http.MethodPost || (r.URL.Path != prefix+"v2/host" && r.URL.Path != prefix+"v2/identity") {
			http.NotFound(w, r)
			return
		}
		key, ok := strings.CutPrefix(r.Header.Get("Authorization"), "Bearer ")
		if !ok || !credential.MatchString(key) {
			proxy.ServeHTTP(w, r)
			return
		}
		request := statusRequest{room: key}
		if r.URL.Path == prefix+"v2/host" {
			body, err := io.ReadAll(http.MaxBytesReader(w, r.Body, 8192))
			r.Body.Close()
			if err != nil {
				w.WriteHeader(http.StatusBadRequest)
				return
			}
			r.Body = io.NopCloser(bytes.NewReader(body))
			var host struct{ HostID, Cert string }
			if json.Unmarshal(body, &host) != nil || !uuid.MatchString(host.HostID) || !validCert(host.Cert) {
				proxy.ServeHTTP(w, r)
				return
			}
			status := r.Header.Get("X-PiuLink-Public-Direct")
			if status != "enabled" && status != "disabled" {
				status = ""
			}
			request.room = roomKey(key, host.HostID)
			mu.Lock()
			nextSeq++
			seq := nextSeq
			mu.Unlock()
			request.host = &hostPoll{
				cert:         host.Cert,
				seq:          seq,
				publicDirect: status,
				peer:         normalizePeerKey(resolvePeerIP(r)),
			}
		}
		proxy.ServeHTTP(w, r.WithContext(context.WithValue(r.Context(), statusRequestKey{}, request)))
	})
}

func servePublicStatusProxy(ctx context.Context) error {
	upstream := &url.URL{Scheme: "http", Host: "127.0.0.1:5086"}
	server := &http.Server{
		Addr: "127.0.0.1:5087", Handler: publicStatusProxy(upstream, time.Now),
		ReadTimeout: 4 * time.Second, ReadHeaderTimeout: 3 * time.Second,
		WriteTimeout: 35 * time.Second, IdleTimeout: 10 * time.Second, MaxHeaderBytes: 4096,
		BaseContext: func(net.Listener) context.Context { return ctx },
	}
	return serveHTTPWithGracefulShutdown(ctx, server, nil, nil, 10*time.Second, nil, nil)
}
