def load_config(path):
    """Read `key = value` lines. A # starts a comment."""
    values = {}
    with open(path) as file:
        for line in file:
            line = line.split("#")[0].strip()
            if line:
                key, _, value = line.partition("=")
                values[key.strip()] = value.strip()
    return values
