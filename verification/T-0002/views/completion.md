# filescape: completion criteria

_Generated. Do not edit._

## T-0001 Review baseline: build, tests, feature inventory, screenshot harness (closed)

| Criterion | Status | Claims |
| --- | --- | --- |
| R1-1 The build and test results are recorded with the commit, and every test failure is either… | met (agreed) | C-002 |
| R1-2 research/T-0001/feature-inventory.md lists every documented feature with its doc and code… | met (agreed) | C-004 |
| R1-3 The sandbox scripts recreate the test trees from nothing, and write nothing outside the s… | met (agreed) | C-001 |
| R1-4 research/T-0001/harness.md explains how to build, launch, drive and screenshot the app, w… | met (agreed) | C-003 |

## T-0002 File operations safety review (copy, move, trash, delete, undo, eject) (open)

| Criterion | Status | Claims |
| --- | --- | --- |
| R2-1 Every operation in the inventory has been exercised in the sandbox, with a test matrix sh… | not started | - |
| R2-2 Every S1 and S2 finding is fixed in its own commit with a regression test where one is po… | not started | - |
| R2-3 No path in the reviewed code can delete or overwrite a source before the destination is c… | not started | - |
