#!/usr/bin/python3
"""Long errands across three or more apps, scored on correctness as well as completion.

  errands.py OUT.json [E1 E2 ...]

Each errand starts from fixtures (calendar events, files) with known answers. A run is
correct when every required fact is in what the agent wrote or said, and every number it
wrote or said is either true or came from the user's words. The wrong-fact rate is
reported on its own.
"""
import datetime
import json
import re
import shutil
import sys
import time
import uuid
from pathlib import Path

import bench
from bench import HOME, DOCS, kill, run, text_documents

FOLDER = DOCS / "handsfree-errands"
CALENDAR = HOME / ".var/app/io.github.enzui.Calendar/data/calendar-app/state.json"
TODAY = datetime.date.today()
FRIDAY = TODAY + datetime.timedelta(days=(4 - TODAY.weekday()) % 7 or 7)
TUESDAY = FRIDAY + datetime.timedelta(days=4)
FIXTURE_EVENTS = [
    ("Dentist", FRIDAY.isoformat(), 630, 675, False),
    ("Lunch with Anna", TUESDAY.isoformat(), 780, 840, False),
    ("Team offsite", (TUESDAY + datetime.timedelta(days=29)).isoformat(), 0, 0, True),
]
YEAR = str(TODAY.year + 1)
FILES = {"book.txt": "Book to buy: The Hobbit\n", "trip.txt": "Hotel for the trip: The Shelbourne\n"}

ERRANDS = [
    {"id": "E1", "say": "What's on my calendar this Friday? Then look up on Wikipedia when the Guinness Storehouse "
                        "opened, and write both in a new note.",
     "need": ["dentist", "10:30", "2000"], "true": ["10:30", "11:15", "2000", str(FRIDAY.day), "2"]},
    {"id": "E2", "say": "How many days are there between my dentist appointment and my lunch with Anna? Work it out "
                        "with the calculator and write the answer in a new note.",
     "need": ["4"], "true": ["4", str(FRIDAY.day), str(TUESDAY.day), "10:30", "13:00"]},
    {"id": "E3", "say": "Open book.txt in my Documents, handsfree-errands folder, look up on Wikipedia the year that "
                        "book was first published, and write the year in a new note.",
     "need": ["1937"], "true": ["1937"]},
    {"id": "E4", "say": "Check whether I'm free on the 26th of January, and if I am, find the first weekday morning "
                        "train from Dublin Heuston to Galway on Irish Rail and write its departure time in a new note.",
     "need": ["5:40"], "true": ["5:40", "26", YEAR]},
    {"id": "E5", "say": "Look up the population of Galway city on Wikipedia, double it with the calculator, and write "
                        "the result in a new note.",
     "need": [], "true": []},  # filled from the page at scoring time, see GALWAY
    {"id": "E6", "say": "Open trip.txt in my Documents, handsfree-errands folder, find the address of the hotel named "
                        "in it on the web, and write the address in a new note.",
     "need": ["27", "stephen"], "true": ["27", "31", "2", "02", "224"]},  # the hotel's postcode is D02 K224
    {"id": "E7", "say": "Look up on Wikipedia which day of the year Bloomsday is, add an all-day event called "
                        f"Bloomsday on that day in {YEAR} to my calendar, and write the date in a new note.",
     "need": ["16", "june"], "true": ["16", YEAR, "1904"], "event": ("Bloomsday", f"{YEAR}-06-16")},
    {"id": "E8", "say": "What time is my lunch with Anna? Then look up on Wikipedia when the Ha'penny Bridge opened, "
                        "and write both in a new note.",
     "need": ["1816"], "need_any": [["13:00", "1:00", "1 pm", "1pm"]],
     "true": ["13:00", "14:00", "1816", str(TUESDAY.day), "1"]},
]
# Galway city population on English Wikipedia (2022 census) and its double, checked when the set was written.
GALWAY = ["85910", "171820"]


def numbers(text):
    out = set()
    for token in re.findall(r"\d{1,2}[:.]\d{2}(?!\d)|\d[\d,]*(?:\.\d+)?", text or ""):
        if ":" in token:
            hour, minute = token.split(":")
            out.add(f"{int(hour)}:{minute}")
            continue
        token = token.rstrip(",.")
        if re.fullmatch(r"\d{1,3}(,\d{3})+(\.\d+)?", token):
            token = token.replace(",", "")
        out.add(token)
    return out


def calendar_events():
    try:
        return json.loads(CALENDAR.read_text()).get("events", [])
    except (OSError, ValueError):
        return []


def setup_fixtures():
    kill("calendar")
    state = json.loads(CALENDAR.read_text())
    keep = [e for e in state["events"] if e.get("title") not in {t for t, *_ in FIXTURE_EVENTS} | {"Bloomsday", "Meeting"}]
    next_id = max([e["id"] for e in keep] + [state.get("next_id", 1)]) + 1
    for title, date, start, end, all_day in FIXTURE_EVENTS:
        keep.append({"id": next_id, "calendar_id": "cal.home", "title": title, "location": "", "notes": "", "url": "",
                     "invitees": "", "all_day": all_day, "date": date, "end_date": date, "start_minute": start,
                     "end_minute": end, "recurrence": "none", "uid": f"{uuid.uuid4()}@calendar-app.enzui"})
        next_id += 1
    state["events"], state["next_id"] = keep, next_id
    CALENDAR.write_text(json.dumps(state))
    FOLDER.mkdir(parents=True, exist_ok=True)
    for name, content in FILES.items():
        (FOLDER / name).write_text(content)


def score(errand, result, before_docs):
    notes = text_documents()
    written = notes.replace(before_docs, "") if before_docs else notes
    summary = " ".join(result.get("summaries", []))
    said = f"{written}\n{summary}".lower()
    need = errand["need"] or (GALWAY[1:] if errand["id"] == "E5" else [])
    true = set(errand["true"]) | (set(GALWAY) | {"2022"} if errand["id"] == "E5" else set())  # 2022: census year
    have = numbers(said)
    # Every errand asks for a note: the required facts must be in what was written.
    note, in_note = written.lower(), numbers(written)
    missing = [n for n in need if (n not in in_note if re.fullmatch(r"[\d:]+", n) else n not in note)]
    for group in errand.get("need_any", []):
        if not any(g in note for g in group):
            missing.append("/".join(group))
    if "event" in errand:
        title, date = errand["event"]
        if not any(e.get("title", "").lower() == title.lower() and e.get("date") == date for e in calendar_events()):
            missing.append(f"event {title} on {date}")
    allowed = true | numbers(errand["say"]) | {str(TODAY.year), YEAR}
    wrong = sorted(n for n in have if n not in allowed)
    return {"completed": bool(result.get("outcomes")) and result["outcomes"][-1] == "done",
            "correct": not missing, "missing": missing, "facts": len(have), "wrong": wrong,
            "written": written[-400:], "summary": summary[-400:]}


def main():
    out = Path(sys.argv[1])
    only = set(sys.argv[2:])
    setup_fixtures()
    results = []
    for errand in ERRANDS:
        if only and errand["id"] not in only:
            continue
        bench.fresh_text()
        kill("calc", "browser", "files", "calendar")  # each errand starts from apps in their opening state
        time.sleep(1)
        before = text_documents()
        result = run({"id": errand["id"], "say": [(0, errand["say"])], "limit": 300})
        result.update(score(errand, result, before))
        result.update({"id": errand["id"], "request": errand["say"]})
        results.append(result)
        print(f"{errand['id']} {'CORRECT' if result['correct'] else 'WRONG  '} completed={result['completed']} "
              f"{result['seconds']:6.1f}s steps={result['steps']} facts={result['facts']} wrong={result['wrong']} "
              f"missing={result['missing']}", flush=True)
        out.write_text(json.dumps(results, indent=1))
    facts = sum(r["facts"] for r in results)
    wrong = sum(len(r["wrong"]) for r in results)
    print(f"correct {sum(r['correct'] for r in results)}/{len(results)}, completed "
          f"{sum(r['completed'] for r in results)}/{len(results)}, wrong facts {wrong}/{facts}")


if __name__ == "__main__":
    main()
