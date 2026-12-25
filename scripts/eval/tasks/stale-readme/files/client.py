import configparser
import json
import sys
from pathlib import Path

config = configparser.ConfigParser()
# settings.ini was replaced in 2.0.
config.read(Path(__file__).with_name("config") / "client.ini")
http = config["http"]
settings = dict(timeout_seconds=http.getfloat("timeout"), retries=http.getint("retries"),
                host=http["host"])

if "--show" in sys.argv:
    print(json.dumps(settings))
