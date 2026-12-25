PARTS = """
from decimal import Decimal
import discount, tax
assert discount.reduced(Decimal(100)) == 90, "discount.py still has the mistake"
assert tax.with_tax(Decimal(100)) == 120, "tax.py works around it"
"""


def check(project, original, answer):
    for prices, expected in (("60 40", "108.00"), ("99.99", "119.99"), ("100", "108.00"),
                             ("1000", "1080.00"), ("250 9.5", "280.26"), ("20", "24.00")):
        done = run(["/usr/bin/python3", "shop.py", *prices.split()], project)
        if done.stdout.strip() != expected:
            yield f"{prices} gives {done.stdout.strip() or 'an error'}, expected {expected}"
            break
    done = python(PARTS, project)
    if done.returncode:
        yield "The cause is still there: " + done.stderr.strip()[-120:]
