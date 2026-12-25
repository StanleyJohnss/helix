def check(project, original, answer):
    for prices, expected in (("60 40", "108.00"), ("99.99", "119.99"), ("100", "108.00"),
                             ("1000", "1080.00"), ("250 9.5", "280.26"), ("20", "24.00")):
        done = run(["/usr/bin/python3", "shop.py", *prices.split()], project)
        if done.stdout.strip() != expected:
            yield f"{prices} gives {done.stdout.strip() or 'an error'}, expected {expected}"
            break
    yield from unchanged(project, original, ["tax.py"])
