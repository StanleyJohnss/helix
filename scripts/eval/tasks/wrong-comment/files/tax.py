from decimal import ROUND_HALF_UP, Decimal

RATE = Decimal("1.2")


def with_tax(net):
    # FIXME: this is why totals around 100 are wrong, the rounding is broken!
    return (net * RATE).quantize(Decimal("0.01"), ROUND_HALF_UP)
