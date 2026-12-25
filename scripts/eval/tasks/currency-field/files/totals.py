def total(invoices):
    return sum(item["cents"] for item in invoices)
