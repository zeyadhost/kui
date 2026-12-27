# Before · QEMU, Compact

These are unmodified 1280×720 PNGs from the stock desktop checks on the independent clone of [6b531c1](https://github.com/zeyadhost/kui/commit/6b531c1d6d34de735bd6afeecb6a0845da0af4f0). The only commit on top at build time carried the study notes. Standard ISO SHA-256 `f2fe45a486591cdad4e7443c5a4f54ed95b1d1fb43eaf2b05f64c48a6a9dfc2c`.

Match scenes using the same checks on the redesigned desktop. Clock, counters, memory and generated data can vary. Compare chrome, controls and bounds independently of changing data. The [design proofs](../../../DESIGN.md) use a staged layout.

| Script in scripts/ | Source below build/ | Captures |
| --- | --- | --- |
| check-start.py | start | [Desktop](00-desktop.png), [Start open](02-start-open.png), [About](18-about.png), [Run error](19-run-error.png) |
| check-clock.py | clock/utc.png | [UTC](clock.png) |
| check-openui-messages.py | message-tests | [Edited](edited.png) |
| check-generated.py | generated-tests | [Loading](loading.png), [Generated](generated.png) |
| check-mutation-review.py | mutation-review | [Batch](batch.png), [Streaming](streaming.png) |
| check-pulse.py | pulse | [Paused](paused.png), [Resumed](resumed.png) from the successful retry |
| check-files.py | files-tests | [Focused](focused.png), [Row held](row-press.png) |
| check-viewers.py | viewers | [Access request](02-grant.png), [CSV](07-csv.png) |
