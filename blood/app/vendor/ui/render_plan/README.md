# `ui.render_plan`

Pure, zero-FFI ordered, device-independent render pass graph and external texture lease tracker (`namespace ui.render_plan`; `caps: []`). Tracks strictly backward pass dependencies, texture generations, and fences without crossing platform handles into the port.

## Key files

- `package.blood` — package manifest
- `contract.blood` — public `RenderPlan`, `Pass`, `PassId`, `Texture`, `Fence`, `PlanError`, and `LeaseTracker` API
- `plan.blood` — slot binding, generation retirement, and lease-tracking internals
- `plan_tests.blood` — unit tests

## Check & test

```sh
blood check pkg/ui/render_plan/
blood test pkg/ui/render_plan/
```
