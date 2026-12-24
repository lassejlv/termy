# `ui.handoff`

Pure, zero-FFI versioned state-record codec (`BUI1` framing) and resident motion-sample handoff (`namespace ui.handoff`; `caps: []`). Only reloadable application data crosses the codec; the host keeps windows, documents, input sessions, and motion tracks alive across images.

## Key files

- `package.blood` — package manifest
- `contract.blood` — public `Writer`, `Reader`, `Buf`, `Value`, `DecodeError`, `MorphSnapshot`, and `resume` API
- `handoff.blood` — framing offsets, kind widths, and field-walk codec internals
- `handoff_tests.blood` — unit tests

## Check & test

```sh
blood check pkg/ui/handoff/
blood test pkg/ui/handoff/
```
