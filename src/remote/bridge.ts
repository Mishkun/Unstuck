// Executed inside the SSH process. Credentials never leave this process.
// Each request resolves the current descriptor, including after service rotation.
export const REMOTE_BRIDGE = String.raw`
import base64, http.client, json, os, stat, sys, threading
from urllib.parse import urlsplit

lock = threading.Lock()
connections = {}
def emit(value):
    with lock:
        sys.stdout.write(json.dumps(value, separators=(",", ":")) + "\n")
        sys.stdout.flush()

def descriptor():
    root = os.environ.get("XDG_STATE_HOME") or os.path.expanduser("~/.local/state")
    path = os.environ.get("ASYNC_INBOX_SERVICE_FILE") or os.path.join(root, "opencode", "service.json")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    with os.fdopen(fd) as f:
        meta = os.fstat(f.fileno())
        if not stat.S_ISREG(meta.st_mode) or meta.st_uid != os.getuid() or meta.st_size > 65536:
            raise ValueError()
        info = json.load(f)
    url = urlsplit(info["url"])
    if url.scheme != "http" or url.hostname not in ("127.0.0.1", "::1", "localhost") or url.username or url.password or url.path not in ("", "/") or url.query or url.fragment:
        raise ValueError()
    password = info.get("password")
    if not isinstance(password, str) or not password:
        raise ValueError()
    port = url.port
    if not port or not (1 <= port <= 65535):
        raise ValueError()
    return url.hostname, port, password

def request(frame):
    ident = frame["id"]
    connection = None
    try:
        host, port, password = descriptor()
        path = frame["path"]
        if not path.startswith("/api/") or path.startswith("//") or "\r" in path or "\n" in path:
            raise ValueError()
        connection = http.client.HTTPConnection(host, port, timeout=15)
        with lock:
            if ident not in connections:
                return
            connections[ident] = (connection, None)
        headers = {k:v for k,v in frame.get("headers", {}).items() if k.lower() not in ("authorization", "host", "connection", "transfer-encoding", "content-length")}
        headers["Authorization"] = "Basic " + base64.b64encode(("opencode:" + password).encode()).decode()
        body = base64.b64decode(frame.get("body", ""), validate=True)
        connection.request(frame["method"], path, body=body, headers=headers)
        transport_socket = connection.sock
        with lock:
            if ident not in connections:
                return
            connections[ident] = (connection, transport_socket)
        response = connection.getresponse()
        emit({"id":ident, "status":response.status, "headers":{k:v for k,v in response.getheaders() if k.lower() not in ("connection", "transfer-encoding", "content-length")}})
        # SSE may legitimately be idle. Closing the connection still interrupts it.
        if transport_socket and "text/event-stream" in response.getheader("Content-Type", ""):
            transport_socket.settimeout(None)
        while True:
            chunk = response.read1(32768)
            if not chunk:
                break
            emit({"id":ident, "body":base64.b64encode(chunk).decode()})
        emit({"id":ident, "end":True})
    except Exception:
        # Neither exceptions nor descriptor/HTTP payloads are diagnostic output.
        emit({"id":ident, "error":"Remote service unavailable"})
    finally:
        with lock:
            connections.pop(ident, None)
        if connection:
            connection.close()

try:
    descriptor()
    emit({"ready":True})
    for line in sys.stdin:
        frame = json.loads(line)
        if "cancel" in frame:
            ident = frame["cancel"]
            with lock:
                active = connections.pop(ident, None)
            if active:
                import socket
                connection, transport_socket = active
                try:
                    if transport_socket:
                        transport_socket.shutdown(socket.SHUT_RDWR)
                except OSError:
                    pass
                connection.close()
            continue
        if len(connections) >= 64:
            emit({"id":frame["id"], "error":"Remote service busy"})
            continue
        with lock:
            connections[frame["id"]] = None
        threading.Thread(target=request, args=(frame,), daemon=True).start()
except Exception:
    pass
`
