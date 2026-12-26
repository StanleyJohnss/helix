from datetime import datetime


def minutes(opened, closed, as_of):
    start = datetime.fromisoformat(opened)
    end = datetime.fromisoformat(closed or as_of)
    return (end - start).seconds // 60
