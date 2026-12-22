#!/usr/bin/env bash
# Throwaway, on a hosted runner only: this machine's release storage is a
# local server that answers 504 to everything.
set -euo pipefail
host=release-assets.githubusercontent.com
d="$RUNNER_TEMP/outage"; mkdir -p "$d"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj "/CN=$host" \
    -addext "subjectAltName=DNS:$host" -keyout "$d/key" -out "$d/crt" 2>/dev/null
sudo cp "$d/crt" /usr/local/share/ca-certificates/outage.crt
sudo update-ca-certificates >/dev/null
cat > "$d/serve.py" <<'P'
import http.server, ssl, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self): self.send_response(504); self.send_header("Content-Length", "0"); self.end_headers()
    do_HEAD = do_GET
s = http.server.ThreadingHTTPServer(("127.0.0.1", 443), H)
c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER); c.load_cert_chain(sys.argv[1] + "/crt", sys.argv[1] + "/key")
s.socket = c.wrap_socket(s.socket, server_side=True); s.serve_forever()
P
sudo nohup python3 "$d/serve.py" "$d" >"$d/log" 2>&1 &
echo "127.0.0.1 $host" | sudo tee -a /etc/hosts
for _ in $(seq 20); do
    [ "$(curl -s -o /dev/null -w '%{http_code}' "https://$host/")" = 504 ] && exit 0
    sleep 0.5
done
echo "the outage did not take effect" >&2; exit 1
