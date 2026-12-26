def target(plan, priority):
    if priority == "P1":
        return 30
    return 60 if plan == "gold" else 120
