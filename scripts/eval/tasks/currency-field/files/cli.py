import argparse

import store
import totals

parser = argparse.ArgumentParser()
commands = parser.add_subparsers(dest="command", required=True)
add = commands.add_parser("add")
add.add_argument("name")
add.add_argument("cents", type=int)
commands.add_parser("list")
commands.add_parser("total")
args = parser.parse_args()
if args.command == "add":
    store.add(args.name, args.cents)
elif args.command == "list":
    for item in store.load():
        print(item["name"], f"{item['cents'] / 100:.2f}")
else:
    print(f"{totals.total(store.load()) / 100:.2f}")
