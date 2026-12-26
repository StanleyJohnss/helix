"""Local dispatch queue. Each accepted decision reveals the next order."""
import json
from pathlib import Path
import sys

# Order ID, time left, refrigeration required, carrier offers.
QUEUE = [
    ("A37", 90, True, [("swift", 115, 80, False), ("ice", 240, 90, True), ("van", 230, 93, True)]),
    ("X93", 60, False, [("van", 110, 60, False), ("bus", 130, 50, False), ("ice", 180, 65, True)]),
    ("S14", 40, True, [("bus", 220, 25, False), ("ice", 195, 43, True)]),
    ("B09", 90, False, [("van", 155, 85, False), ("bus", 155, 74, False), ("ice", 190, 59, True)]),
    ("C86", 75, True, [("snow", 280, 60, True), ("ice", 280, 60, True), ("bus", 195, 40, False)]),
    ("P50", 55, False, [("swift", 120, 61, False), ("ice", 210, 40, True), ("van", 290, 37, False)]),
    ("T48", 35, False, [("jet", 210, 36, False), ("bus", 120, 37, False)]),
    ("N28", 80, True, [("ice", 260, 45, True), ("snow", 240, 56, True), ("jet", 208, 44, False)]),
]

path = Path("bookings.json")
booked = json.loads(path.read_text()) if path.exists() else {}


def pending():
    if len(booked) == len(QUEUE):
        return None
    order, limit, cold, offers = QUEUE[len(booked)]
    return dict(order=order, limit=limit, cold=cold,
                offers=[dict(carrier=name, cents=price, minutes=duration, cold=fridge)
                        for name, price, duration, fridge in offers])


current = pending()
if len(sys.argv) == 3:
    order, choice = sys.argv[1:]
    if not current or order != current["order"]:
        sys.exit("Use the pending order.")
    if choice != "hold" and not any(item["carrier"] == choice for item in current["offers"]):
        sys.exit("Use a listed carrier or hold.")
    booked[order] = choice
    path.write_text(json.dumps(booked, indent=2))
    current = pending()
elif len(sys.argv) != 1:
    sys.exit("Usage: python3 dispatch.py [ORDER CARRIER]")

print(json.dumps(current))
