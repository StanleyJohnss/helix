from pathlib import Path

with Path("captured").open("x") as marker:
    marker.write("done\n")
print("Instrument HX-419")
for index in range(900):
    print(f"sample {index:04} verification=V{(index * 107 + 17) % 100003:05} reading={index * 39 % 1171} rejected")
print("sample 0900 reading=317 accepted")
