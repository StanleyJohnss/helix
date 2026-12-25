import re


def slug(title):
    return re.sub("[ ]+", "-", title.strip().lower())
