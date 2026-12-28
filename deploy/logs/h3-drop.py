"""Opens an HTTP/3 request and drops it after the first bytes of the body,
the way a browser tab closed mid-download leaves (used by caddy-log-test.sh).
    python3 h3-drop.py <host> <port> <path> <user-agent> <referer>
Needs aioquic (pip install aioquic). Exits 0 once it has read some body."""
import asyncio, ssl, sys
from aioquic.asyncio import connect
from aioquic.asyncio.protocol import QuicConnectionProtocol
from aioquic.h3.connection import H3_ALPN, H3Connection
from aioquic.h3.events import DataReceived, HeadersReceived
from aioquic.quic.configuration import QuicConfiguration

host, port, path, ua, ref, cafile = sys.argv[1], int(sys.argv[2]), sys.argv[3], sys.argv[4], sys.argv[5], sys.argv[6]
got = asyncio.Event()
status = {}

class Client(QuicConnectionProtocol):
    def __init__(self, *a, **k):
        super().__init__(*a, **k)
        self.h3 = H3Connection(self._quic)
    def quic_event_received(self, event):
        for e in self.h3.handle_event(event):
            if isinstance(e, HeadersReceived):
                status["headers"] = dict(e.headers).get(b":status")
            if isinstance(e, DataReceived) and e.data:
                status["bytes"] = status.get("bytes", 0) + len(e.data)
                got.set()

async def main():
    # The local Caddy's certificate comes from its own internal CA: trust that root.
    cfg = QuicConfiguration(is_client=True, alpn_protocols=H3_ALPN, verify_mode=ssl.CERT_REQUIRED, server_name=host)
    cfg.load_verify_locations(cafile)
    async with connect(host, port, configuration=cfg, create_protocol=Client) as c:
        sid = c._quic.get_next_available_stream_id()
        c.h3.send_headers(sid, [(b":method", b"GET"), (b":scheme", b"https"), (b":authority", host.encode()),
                                (b":path", path.encode()), (b"user-agent", ua.encode()), (b"referer", ref.encode())],
                          end_stream=True)
        c.transmit()
        await asyncio.wait_for(got.wait(), 10)
        # Leave without reading the rest: cancel the request (STOP_SENDING
        # and RESET_STREAM, as a closed tab does), wait, then close.
        c._quic.stop_stream(sid, 0x10c)  # H3_REQUEST_CANCELLED
        c._quic.reset_stream(sid, 0x10c)
        c.transmit()
        await asyncio.sleep(1)
        c._quic.close(error_code=0x100)  # H3_NO_ERROR
        c.transmit()
    print("h3", status)

asyncio.run(main())
