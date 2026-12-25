import json

QUEUES = {
    "access": [411, 460, 509, 551, 593],
    "billing": [418, 453, 502, 537, 572],
    "closed": [446, 481, 530, 579],
    "delivery": [432, 474, 523, 565, 607],
    "finance": [425, 467, 488, 516, 558, 586, 614],
    "outage": [439, 495, 544, 600],
}


def check(project, original, answer):
    truth = {str(number): queue for queue, numbers in QUEUES.items() for number in numbers}
    filed = json.loads((project / "filed.json").read_text())
    missing = truth.keys() - filed.keys()
    if missing:
        yield f"{len(missing)} tickets are not filed"
    wrong = [key for key, queue in truth.items() if filed.get(key, queue) != queue]
    if wrong:
        yield f"{len(wrong)} tickets are in another queue: {', '.join(wrong)}"
    yield from unchanged(project, original, files(original))
