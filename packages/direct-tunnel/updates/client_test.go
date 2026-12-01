package updates

import (
	"bytes"
	"compress/gzip"
	"crypto/sha256"
	"encoding/json"
	"fmt"
	"io"
	"math/rand"
	"net/http"
	"os"
	"path/filepath"
	"strings"
	"testing"
)

type roundTrip func(*http.Request) (*http.Response, error)

func (f roundTrip) RoundTrip(r *http.Request) (*http.Response, error) { return f(r) }
func hash(data []byte) string                                         { return fmt.Sprintf("%x", sha256.Sum256(data)) }

func TestPrepareConfirmedRejectsChangedRelease(t *testing.T) {
	confirmed := Release{"0.2.10", "release-10", "installer.zip", 1, hash([]byte("old")), hash([]byte("map")), ""}
	saved := httpClient
	t.Cleanup(func() { httpClient = saved })
	for _, name := range []string{"version changed", "installer replaced"} {
		t.Run(name, func(t *testing.T) {
			current := confirmed
			if name == "version changed" {
				current.Version = "0.2.11"
			} else {
				current.SHA256 = hash([]byte("new"))
			}
			catalog, err := json.Marshal(map[string]Release{"client": current})
			if err != nil {
				t.Fatal(err)
			}
			httpClient = &http.Client{Transport: roundTrip(func(r *http.Request) (*http.Response, error) {
				if r.URL.String() != official+"channels.json" {
					t.Fatalf("unexpected request after mismatched confirmation: %s", r.URL)
				}
				return &http.Response{StatusCode: http.StatusOK, Body: io.NopCloser(bytes.NewReader(catalog))}, nil
			})}
			result, err := PrepareConfirmed("client", "0.2.9", t.TempDir(), "", confirmed.Version, confirmed.SHA256)
			if err == nil || !strings.Contains(err.Error(), "available release changed") || result != nil {
				t.Fatalf("expected changed-release error, got result=%+v, err=%v", result, err)
			}
		})
	}
}

func TestVerifiedRangeUpdate(t *testing.T) {
	old := make([]byte, 4<<20)
	rand.New(rand.NewSource(19)).Read(old)
	target := append([]byte(nil), old...)
	copy(target[1<<20:], bytes.Repeat([]byte("new release"), 12000))
	target[3<<20] ^= 1
	blocks, e := Map(bytes.NewReader(target))
	if e != nil {
		t.Fatal(e)
	}
	var packed bytes.Buffer
	z := gzip.NewWriter(&packed)
	if e = json.NewEncoder(z).Encode(blocks); e != nil {
		t.Fatal(e)
	}
	if e = z.Close(); e != nil {
		t.Fatal(e)
	}
	rel := Release{"0.2.10", "release-10", "installer.zip", int64(len(target)), hash(target), hash(packed.Bytes()), ""}
	cat, _ := json.Marshal(map[string]Release{"client": rel})
	saved := httpClient
	t.Cleanup(func() { httpClient = saved })
	for _, mode := range []string{"range", "mirror", "mirror-corrupt", "no-seed", "identical", "full-response", "late-full", "bad-map", "bad-range", "truncated", "corrupt"} {
		t.Run(mode, func(t *testing.T) {
			cache := t.TempDir()
			seed := ""
			if mode != "no-seed" {
				seed = filepath.Join(cache, "old.zip")
				data := old
				if mode == "identical" {
					data = target
				}
				if err := os.WriteFile(seed, data, 0600); err != nil {
					t.Fatal(err)
				}
			}
			var received int64
			httpClient = &http.Client{Transport: roundTrip(func(r *http.Request) (*http.Response, error) {
				var body []byte
				status := 200
				h := make(http.Header)
				address := r.URL.String()
				mirror := strings.HasPrefix(address, official) || strings.HasPrefix(address, cdn)
				if mirror {
					if mode != "mirror" && mode != "mirror-corrupt" {
						return &http.Response{StatusCode: 503, Body: io.NopCloser(strings.NewReader("")), Request: r}, nil
					}
					if strings.HasPrefix(address, official) {
						if address != official+"channels.json" {
							t.Fatalf("VPS was asked for an update payload: %s", address)
						}
						address = raw + "channels.json"
					} else {
						address = strings.TrimPrefix(address, cdn)
					}
				} else if mode == "mirror" {
					t.Fatalf("healthy website still requested GitHub: %s", address)
				}
				switch address {
				case raw + "channels.json":
					body = cat
				case raw + "maps/" + rel.MapSHA256 + ".gz":
					body = packed.Bytes()
					if mode == "bad-map" {
						body = []byte("bad")
					}
				case release + rel.Tag + "/" + rel.Name:
					var first, last int
					if n, _ := fmt.Sscanf(r.Header.Get("Range"), "bytes=%d-%d", &first, &last); n != 2 || first < 0 || last < first || last >= len(target) {
						t.Fatalf("bad request range")
					}
					status = 206
					body = target[first : last+1]
					h.Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", first, last, len(target)))
					switch mode {
					case "full-response":
						status = 200
						body = target
					case "late-full":
						if received > 0 {
							status = 200
							body = target
						}
					case "bad-range":
						h.Set("Content-Range", "invalid")
					case "truncated":
						body = body[:len(body)-1]
					case "corrupt":
						body = append([]byte(nil), body...)
						body[0] ^= 0xff
					}
					if mirror && mode == "mirror-corrupt" {
						body = append([]byte(nil), body...)
						body[0] ^= 0xff
					} else {
						received += int64(len(body))
					}
				default:
					t.Fatalf("unexpected URL %v", r.URL)
				}
				return &http.Response{StatusCode: status, Header: h, Body: io.NopCloser(bytes.NewReader(body)), Request: r}, nil
			})}
			out, err := PrepareConfirmed("client", "0.2.9", cache, seed, rel.Version, rel.SHA256)
			if strings.HasPrefix(mode, "bad-") || mode == "truncated" || mode == "corrupt" {
				if err == nil || out != nil {
					t.Fatal("accepted corrupt update")
				}
				entries, _ := os.ReadDir(filepath.Join(cache, "client"))
				if len(entries) != 0 {
					t.Fatal("left unverified output")
				}
				return
			}
			if err != nil || digestFile(out.Path) != rel.SHA256 {
				t.Fatalf("update failed: %v", err)
			}
			if mode == "late-full" && (received <= rel.Bytes || out.Reused != 0) {
				t.Fatal("late full response did not replace partial ranges")
			}
			if received != out.Downloaded || (mode != "late-full" && out.Downloaded+out.Reused != rel.Bytes) {
				t.Fatal("incorrect byte accounting")
			}
			if mode == "range" && (received == 0 || received > int64(len(target)/2)) {
				t.Fatalf("unexpected transfer: %d", received)
			}
			already, e := Prepare("client", "0.2.9", cache, "")
			if e != nil || already.Downloaded != 0 || already.Path != out.Path {
				t.Fatal("cache reuse failed")
			}
			for _, v := range []string{"0.2.10", "0.3.0", "1.0.0"} {
				offered, e := Check("client", v)
				if e != nil || offered != nil {
					t.Fatalf("offered downgrade to %s", v)
				}
			}
		})
	}
}
