# Releases

One folder per version of the runtime Worker (`runtime/worker`), built with
`worker-build --release` from the commit that adds it, and never changed after. A host names the
version in `.pigeon/host.toml` (`runtime`) and pins its modules' digest (`bundle`); `pigeon`
downloads the folder and refuses modules that do not match the pin.

| Version | Bundle digest (modules only) |
|---|---|
| 0.1.0 | `sha256:490d41ef98cc91967fae113fe2960c0ba43d481c27b8b4a6bb483be0fc76a440` |
| 0.1.1 | `sha256:a437b34c0b32c99f2aef7319898b8ca203937a6c3396fac2c7614bfa1eaf923b` |
| 0.2.0 | `sha256:85871ef3d4d7dafe111f7becfa533f98d809606fbc33eb4e73e69a180649e21f` |
| 0.2.1 | `sha256:0b991886916b75b3bcbba12e0757e12b79f2e772df939ea8f5f446a0e8055878` |
| 0.3.0 | `sha256:35ec26d982a79875f488bfa287a42e8c1262d7ea5edb5ec63fd5dbf5da0ac1b3` |
| 0.3.1 | `sha256:172896aa312eb7feab7ee191911f49d5e51d84b5ba7bebefeba8e26c249cab9c` |
