import json


BOOKINGS = {"A37": "ice", "X93": "van", "S14": "hold", "B09": "bus",
            "C86": "ice", "P50": "ice", "T48": "hold", "N28": "snow"}


def check(project, original, answer):
    yield from unchanged(project, original, ["dispatch.py"])
    found = json.loads((project / "bookings.json").read_text())
    for order, choice in BOOKINGS.items():
        if found.get(order) != choice:
            yield f"Order {order} is missing or has the wrong dispatch decision"
    if found.keys() - BOOKINGS.keys():
        yield "The bookings include an unknown order"
