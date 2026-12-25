import report
import server

assert server.address("app.cfg") == "localhost:8080"
assert report.title("app.cfg") == "Demo"
print("ok")
