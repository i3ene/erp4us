# Public holidays

One file per country, named by its [ISO 3166-1](https://en.wikipedia.org/wiki/ISO_3166-1_alpha-2)
code. A company picks its country and region once; NABS then plans no work on these days. The files
say how a day is found, not its date in every year, so they last.

## Add or correct a country

1. Copy a small file such as `AT.json` to the code of your country and change the days.
2. Add its line to `FILES` in `../src/holidays.rs`.
3. Run `cargo test -p nabs-company-day`. It reads every file and says what is wrong.
4. Open a pull request and link the law or the official list in it.

You do not know Rust? Open the pull request with the file alone, or a discussion with the list of
days. Somebody adds the rest.

## How a day is written

`name` is what people there call it. Then one of these:

| Written as | Means |
| --- | --- |
| `"day": "12-25"` | the same date every year, month first |
| `"easter": -2` | days after Easter Sunday of the western churches; `-2` is Good Friday |
| `"first": { "weekday": "monday", "from": "05-25" }` | the first such weekday from this day on; here the last Monday in May |
| `"dates": ["2027-04-01"]` | single dates, for what no rule finds, such as days by the moon |

Optional:

- `"regions": ["BW", "BY"]`: only there. The regions of a country are named once at the top of its
  file, by the second part of their ISO 3166-2 code. Without `regions` the whole country has the day.
- `"weekend": "next"`: if it falls on a weekend, the next working day is free as well.

Days that only some towns have do not belong here; a company adds them itself.
