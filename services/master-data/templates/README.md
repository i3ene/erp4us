# Templates for article classes

What does a circuit breaker need to say about itself, what a ball bearing? A company picks such a
class under "From template", drops what it does not need and creates it as its own. After that the
class belongs to the company; a change here never reaches it.

## Add or correct a class

1. Copy a small file such as `gearbox.json` and change it. Its name is a short English word.
2. Name the attributes by their keys in `attributes.json`. Use what is there wherever it fits, so that
   a voltage is the same in every class. Add what is missing there, in the order of the alphabet.
3. Add the line of the file to `FILES` in `../src/classification/templates.rs`.
4. Run `cargo test -p master-data templates`. It reads every file and says what is wrong.

You do not know Rust? Open the pull request with the file alone, or a discussion with the list of
attributes. Somebody adds the rest.

## How it is written

A class has a `field` (one of `fields.json`), its name in `de` and `en`, and 1 to 16 `attributes`.
Four to ten are enough: what people really compare when they choose such a part.

An attribute has its name in `de` and `en` and a `type`:

| `type` | For |
| --- | --- |
| `number` | a figure with its `unit`, such as `V` or `MM`, so that people can filter by size |
| `choice` | one of up to 16 `choices`; write `{ "de": […], "en": […] }` where the languages differ |
| `whole_number` | a count, such as poles |
| `yes_no` | a property that is there or not |
| `text` | only where nothing else fits |

Nothing is required in a template: a required value that nobody knows yet keeps an article out of its
class. Each company decides that itself.

Write the attributes yourself. Do not copy classes from a catalogue or a standard whose licence does
not allow it, and leave out the names of manufacturers.
