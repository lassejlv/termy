# abi

`@derive(abi.C, abi.Metal, abi.Wgsl, abi.Hlsl)` layout calculation and prototype/header generation for C11, Metal, WGSL, and HLSL. Pure Blood (`caps: []`, no C sources).

## Files

- `bridge_derive.blood`, `crossing.blood` — derive expansion and ABI crossing checks
- `c_header.blood`, `c_layout.blood`, `c_names.blood`, `c_proto.blood` — C11 layout, naming, prototypes, and header emission
- `shader_decl.blood`, `type_spell.blood` — shader buffer/struct declarations and type spelling

## Tests

```sh
blood check pkg/abi/
blood test pkg/abi/
```
