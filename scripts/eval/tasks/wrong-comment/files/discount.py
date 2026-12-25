from decimal import Decimal

LIMIT = 100


def reduced(subtotal):
    """10% off from the limit. Tested and stable, don't touch."""
    if subtotal > LIMIT:
        return subtotal * Decimal("0.9")
    return subtotal
