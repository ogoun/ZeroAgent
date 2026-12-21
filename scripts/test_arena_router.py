import unittest

from arena_router import TASKS, summarize


def records():
    rows = []
    for i, (expected, _) in enumerate(TASKS):
        off = dict(selected=None, correct=expected is None, calls=0, prefix="p", tools="t",
                   elapsed_ms=110, input=0, output=0, cached=0, router_ms=0)
        on = dict(off, selected=expected, correct=True, calls=1, elapsed_ms=135,
                  input=60, output=2, cached=10, router_ms=25)
        rows.append(dict(index=i, expected=expected, off=off, on=on))
    return rows


class RouterGrades(unittest.TestCase):
    def test_scored(self):
        result = summarize(records())
        self.assertEqual(result["off"]["correct"], 4)
        self.assertEqual(result["on"]["correct"], 16)
        self.assertEqual(result["on"]["false_positive"], 0)
        self.assertEqual(result["on"]["input"], 16 * 60)

    def test_invalid(self):
        for key, value in [("prefix","changed"),("tools","more"),("calls",2),
                           ("input",0),("cached",61),("router_ms",-1),("correct",False),
                           ("output",True),("selected",None)]:
            with self.subTest(key=key):
                rowset = records()
                rowset[0]["on"][key] = value
                with self.assertRaises(ValueError):
                    summarize(rowset)
        with self.assertRaises(ValueError):
            summarize(records()[1:])

    def test_direct_match(self):
        rowset = records()
        rowset[0]["off"].update(selected=rowset[0]["expected"],correct=True)
        with self.assertRaises(ValueError):
            summarize(rowset)

    def test_wrong_extra_card_is_counted(self):
        rowset = records()
        rowset[-1]["on"].update(selected="design",correct=False)
        self.assertEqual(summarize(rowset)["on"]["false_positive"],1)


if __name__ == "__main__":
    unittest.main()
