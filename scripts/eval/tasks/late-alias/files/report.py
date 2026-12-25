from settings import load_config


def title(path):
    return load_config(path)["name"].title()
