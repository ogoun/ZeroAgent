"""Independent parsers for OPS-006/007. Provide a trusted test binary."""

import http.server
import json
import os
from pathlib import Path
import queue
import re
import subprocess
import sys
import tempfile
import threading
import urllib.request

from google.protobuf.json_format import Parse
from opentelemetry.proto.collector.metrics.v1.metrics_service_pb2 import ExportMetricsServiceRequest
from prometheus_client.parser import text_string_to_metric_families


class Collector(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        size = int(self.headers["Content-Length"])
        assert self.path == "/v1/metrics" and size < 32768
        payload = Parse(self.rfile.read(size), ExportMetricsServiceRequest())
        self.server.samples.put(payload.resource_metrics[0].scope_metrics[0].metrics)
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b"{}")


def check(binary, mode):
    root = Path(__file__).resolve().parents[1] / "target"
    root.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=root) as work, http.server.HTTPServer(("127.0.0.1", 0), Collector) as server:
        server.samples = queue.Queue()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        home = Path(work) / "profile"
        env = {k: v for k, v in os.environ.items() if not k.startswith(("ZAM_", "ZA_", "LLAMA_"))}
        env.update(ZA_HOME=str(home), LLAMA_URL="http://127.0.0.1:1")
        args = [binary, mode, "--metrics", "--otlp-port", str(server.server_port)]
        with subprocess.Popen(args, cwd=work, env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.DEVNULL, stdin=subprocess.DEVNULL) as child:
            thread.start()
            try:
                exported = server.samples.get(timeout=12)
                origin = child.stdout.readline().decode().split("/#")[0]
                assert re.fullmatch(r"http://127\.0\.0\.1:\d+", origin)
                auth = "Bearer " + (home / "metrics.token").read_text(encoding="ascii")
                request = urllib.request.Request(origin + "/metrics", headers={"Authorization": auth})
                opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                with opener.open(request, timeout=3) as response:
                    scanned = list(text_string_to_metric_families(response.read().decode()))
                expected = 16 if mode == "daemon" else 12
                assert len(scanned) == len(exported) == expected
                kinds = {m.samples[0].name: m.type for m in scanned}
                assert len(kinds) == expected
                for m in exported:
                    series = m.WhichOneof("data")
                    assert series in ("sum", "gauge")
                    assert kinds.pop(m.name) == ("counter" if series == "sum" else "gauge")
                    point, = getattr(m, series).data_points
                    assert point.time_unix_nano and not point.attributes
                    assert point.WhichOneof("value") == "as_int" and point.as_int >= 0
                    if series == "sum":
                        assert m.sum.aggregation_temporality == 2 and m.sum.is_monotonic
                        assert 0 < point.start_time_unix_nano <= point.time_unix_nano
                assert not kinds
                return expected
            finally:
                child.terminate()
                server.shutdown()
                thread.join()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("Run with Python assertions enabled")
    print(json.dumps({mode: check(Path(sys.argv[1]).resolve(strict=True), mode)
                      for mode in ("ui", "daemon")}))
