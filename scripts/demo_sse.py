"""Optional loopback fixture. Fixed text, no inference or external requests."""
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import time


class Handler(BaseHTTPRequestHandler):
    def do_POST(self):
        if self.path != "/v1/chat/completions":
            return self.send_error(404)
        if self.headers.get("Authorization"):
            return self.send_error(400, "Do not use credentials for the demo")
        try:
            size = int(self.headers.get("Content-Length", 0))
            if not 0 < size <= 2_000_000:
                return self.send_error(413)
            request = json.loads(self.rfile.read(size))
            if not request.get("stream") or not request.get("messages"):
                return self.send_error(400)
        except (ValueError, AttributeError):
            return self.send_error(400)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream; charset=utf-8")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        try:
            self.wfile.write(b": demo\n\n")
            for text in (
                "本地流式演示\n\n",
                "这是一段固定的测试回复，",
                "用于检查中文显示、",
                "分段更新和停止生成。\n\n",
                "你可以在生成过程中点击「停止」，",
                "再从左侧打开这次会话，",
                "检查已收到的文字是否保留。",
            ):
                value = {"choices": [{"delta": {"content": text}}]}
                data = json.dumps(value, ensure_ascii=False)
                self.wfile.write(("data: " + data + "\n\n").encode("utf-8"))
                self.wfile.flush()
                time.sleep(0.65)
            self.wfile.write(b"data: [DONE]\n\n")
        except (ConnectionResetError, BrokenPipeError, ConnectionAbortedError):
            pass


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 18765), Handler) as server:
        print("http://127.0.0.1:18765/v1/chat/completions   model: demo   Ctrl+C to stop")
        try:
            server.serve_forever()
        except KeyboardInterrupt:
            pass
