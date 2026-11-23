import socket
from http.server import BaseHTTPRequestHandler, HTTPServer
class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        try:
            with socket.create_connection(('db',5432),2): pass
            with socket.create_connection(('cache',6379),2) as conn:
                conn.sendall(b'*1\r\n$4\r\nPING\r\n'); assert b'PONG' in conn.recv(128)
            self.send_response(200); self.end_headers(); self.wfile.write(b'ready')
        except Exception as e:
            self.send_response(503);self.end_headers();self.wfile.write(str(e).encode())
    def log_message(self,*args): pass
HTTPServer(('0.0.0.0',8080),Handler).serve_forever()
