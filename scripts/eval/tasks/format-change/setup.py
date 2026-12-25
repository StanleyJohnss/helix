import csv
import random

random.seed(11)
with open("orders.csv", "w", newline="") as file:
    out = csv.writer(file)
    out.writerow(["id", "region", "status", "amount_cents"])
    for number in range(1, 241):
        out.writerow([number, random.choice(["north", "south", "east", "west"]),
                      random.choice(["paid", "paid", "shipped", "cancelled"]),
                      random.randrange(250, 90000)])
