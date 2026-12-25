import settings


def address(path):
    return "localhost:" + settings.load_config(path)["port"]
