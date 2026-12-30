import pathlib

import real_sites
import recorder
import side_by_side as sbs


def test_rounds_hold_open_tasks_only():
    hidden = {r[0] for s in real_sites.SETS if "holdout" in s for r in real_sites.SETS[s]}
    for names in sbs.ROUNDS.values():
        assert len(sbs.rows_of(names)) == len(names) and not hidden & set(names)


def test_a_task_starts_only_if_it_fits_the_allowance():
    assert sbs.may_start(3000, 3300, 150) and not sbs.may_start(3200, 3300, 150)


def test_judged_by_the_same_check_and_never_passed_over_time():
    run = {"task": "act3_loan", "over": False, "final_state": {"url": "https://www.calculatorsoup.com/calculators/financial/loan-calculator.php"}}
    assert sbs.judge(run, "It is $405.00 a month")["pass"]
    assert not sbs.judge(run, "It is $450")["pass"] and not sbs.judge(run, "")["pass"]
    assert not sbs.judge({**run, "over": True}, "It is $405.00 a month")["pass"]


def test_the_recorder_reads_when_the_video_began():
    assert recorder.began_at("Input #0, gdigrab, from 'desktop':\n  Duration: N/A, start: 1798671302.246123, bitrate") == 1798671302.246123
    assert recorder.began_at("nothing") is None
    assert "2560x1080" in recorder.command(pathlib.Path("a.mkv"), (2560, 1080))


def test_the_words_are_plain_and_free_of_our_reply_format():
    for names in sbs.ROUNDS.values():
        for row in sbs.rows_of(names):
            words = sbs.words_for(real_sites.build(row)["prompt"])
            assert words.isascii() and "action" not in words and "Show the answer" in words
