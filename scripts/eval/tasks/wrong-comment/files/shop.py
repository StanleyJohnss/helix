import sys
from decimal import Decimal

from discount import reduced
from tax import with_tax

subtotal = sum(Decimal(price) for price in sys.argv[1:])
print(f"{with_tax(reduced(subtotal)):.2f}")
