package updates

import (
	"bytes"
	"compress/gzip"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"os"
	"path/filepath"
	"testing"
)

func TestWindowsReleaseUpgrade(t *testing.T) {
	specPath := os.Getenv("PIULINK_WINDOWS_UPGRADE_TEST")
	if specPath == "" {
		t.Skip("set PIULINK_WINDOWS_UPGRADE_TEST to the Windows release test manifest")
	}
	var spec struct {
		Version   string
		Installer string
		Baselines []struct {
			Version   string
			Installer string
		}
	}
	data, err := os.ReadFile(specPath)
	if err != nil {
		t.Fatal(err)
	}
	if err := json.Unmarshal(data, &spec); err != nil {
		t.Fatal(err)
	}
	if len(spec.Baselines) < 2 {
		t.Fatal("supply the previous and at least one older published installer")
	}
	target, err := os.ReadFile(spec.Installer)
	if err != nil {
		t.Fatal(err)
	}
	blocks, err := Map(bytes.NewReader(target))
	if err != nil {
		t.Fatal(err)
	}
	var packed bytes.Buffer
	writer := gzip.NewWriter(&packed)
	if err := json.NewEncoder(writer).Encode(blocks); err != nil {
		t.Fatal(err)
	}
	if err := writer.Close(); err != nil {
		t.Fatal(err)
	}
	rel := Release{
		Version: spec.Version, Tag: "windows-" + spec.Version, Name: filepath.Base(spec.Installer),
		Bytes: int64(len(target)), SHA256: hash(target), MapSHA256: hash(packed.Bytes()),
	}
	catalog, err := json.Marshal(map[string]Release{"win-suite": rel})
	if err != nil {
		t.Fatal(err)
	}
	t.Logf("target SHA-256 %s", rel.SHA256)
	saved := httpClient
	t.Cleanup(func() { httpClient = saved })
	check := func(t *testing.T, installed, seed string, ignoreRange bool) {
		var transferred int64
		httpClient = &http.Client{Transport: roundTrip(func(req *http.Request) (*http.Response, error) {
			response := &http.Response{StatusCode: http.StatusOK, Header: make(http.Header), Request: req}
			var body []byte
			switch req.URL.String() {
			case official + "channels.json":
				body = catalog
			case cdn + raw + "maps/" + rel.MapSHA256 + ".gz":
				body = packed.Bytes()
			case cdn + releasePath(release, rel):
				body = target
				if requested := req.Header.Get("Range"); requested != "" && !ignoreRange {
					var first, last int
					if n, _ := fmt.Sscanf(requested, "bytes=%d-%d", &first, &last); n != 2 || first < 0 || last < first || last >= len(target) {
						t.Fatalf("invalid Range request %q", requested)
					}
					body = target[first : last+1]
					response.StatusCode = http.StatusPartialContent
					response.Header.Set("Content-Range", fmt.Sprintf("bytes %d-%d/%d", first, last, len(target)))
				}
				transferred += int64(len(body))
			default:
				t.Fatalf("unexpected request %s", req.URL)
			}
			response.Body = io.NopCloser(bytes.NewReader(body))
			return response, nil
		})}
		out, err := PrepareConfirmed("win-suite", installed, t.TempDir(), seed, rel.Version, rel.SHA256)
		if err != nil {
			t.Fatal(err)
		}
		if digestFile(out.Path) != rel.SHA256 || out.Downloaded != transferred || out.Downloaded+out.Reused != rel.Bytes {
			t.Fatalf("wrong installer or transfer size: %+v, transferred %d", out, transferred)
		}
		if (seed == "" || ignoreRange) && out.Reused != 0 {
			t.Fatalf("expected a complete download, got %+v", out)
		}
		t.Logf("downloaded %d of %d bytes, reused %d", out.Downloaded, rel.Bytes, out.Reused)
	}
	for _, base := range spec.Baselines {
		t.Run(base.Version, func(t *testing.T) {
			if digest := digestFile(base.Installer); digest == "" || digest == rel.SHA256 {
				t.Fatal("baseline must be a readable, earlier installer")
			}
			check(t, base.Version, base.Installer, false)
		})
	}
	t.Run("no_seed", func(t *testing.T) { check(t, spec.Baselines[0].Version, "", false) })
	t.Run("server_ignores_range", func(t *testing.T) {
		check(t, spec.Baselines[0].Version, spec.Baselines[0].Installer, true)
	})
}
