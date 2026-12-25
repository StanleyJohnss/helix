from pathlib import Path


def clock(second):
    return f"{second // 3600:02}:{second // 60 % 60:02}:{second % 60:02}"


def at(text):
    hours, minutes, seconds = map(int, text.split(":"))
    return hours * 3600 + minutes * 60 + seconds


logs = {"web": [], "cache": [], "database": []}
for second in range(at("08:00:00"), at("10:15:00"), 20):
    for name in logs:
        logs[name].append((second, "INFO", "ok"))
for second in range(at("09:43:20"), at("09:58:10"), 2):
    logs["cache"].append((second, "ERROR", "refill failed: upstream query timed out"))
for second in range(at("09:42:12"), at("09:58:14"), 5):
    logs["web"].append((second, "ERROR", "500 /checkout: no answer from database"))
for second in (at("09:41:07"), at("09:44:31"), at("09:52:02")):
    logs["database"].append((second, "ERROR", "too many connections, 20 of 20 in use"))
logs["cache"].append((at("08:52:10"), "WARN", "slow refill, 1.2 s"))
Path("logs").mkdir()
for name, lines in logs.items():
    Path("logs", f"{name}.log").write_text(
        "".join(f"{clock(a)} {b} {c}\n" for a, b, c in sorted(lines)))
