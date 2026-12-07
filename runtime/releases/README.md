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
| 0.3.1 | `sha256:a7f13d89efa80f93bb6885e49afdf0161380bcb0ca47cb0ea5a87c6e0373735d` |
| 0.3.2 | `sha256:0db4b485a2d16a01064f17b4c0a6396c1c4f994daabbd56399ef64e4ad507c51` |
| 0.3.3 | `sha256:43a6fedcd4ee99a8807201d9a57fe26a6a9e5d34b71c6c4061ae628a445d6e0e` |
| 0.3.4 | `sha256:955aaa67c933fc1fde5ca7e5aca756acfd35852a2a21a0469d8096b104740611` |
| 0.3.5 | `sha256:189226b2152f29f0bcb951ee2a002f16ef297ad51588ca52db2d547a78243824` |
| 0.3.6 | `sha256:f5b52ae528b95f4146598d0ecd81412cff8dc889e37e8f8a58025eb38a659704` |
| 0.3.7 | `sha256:37ff298b546f6688e38f04f8ad3d1988fb68624adfe813d481630500813095b3` |
| 0.3.8 | `sha256:29c8162a13eec3e5d853e0fee77c70bbd870adc1e598d77560e0c5126d38c95c` |
| 0.3.9 | `sha256:868a0b4d56f189de79d126c002506ca4884cfdd85fe56942a2d3d9f806061feb` |
| 0.3.10 | `sha256:65033c8cdcb03c85551b38d08779fc0712a8856778cb75b140b3706f853eeb94` |
| 0.3.11 | `sha256:a3c08aca20fda7b9e92061c44fd8caf36bcf0772dcffd9a0ef13e667841800b4` |
| 0.3.12 | `sha256:766b67b3a9875045f244a9bf9e8c6691c57377fe6a94912c72b190abcee01497` |
| 0.3.13 | `sha256:ca41cb06dd56efb039e796f35a8960743c38c0f4982a4ac8ae44d1abe5894906` |
| 0.3.14 | `sha256:9a965c715413d9218aff79e94ea1a1a6be097f87a673b228a002ef34d464fb41` |
| 0.3.15 | `sha256:202c42eab0e3d754a4fd03535424ee03e67afb6d0cab684a98f5300e07d065d1` |
| 0.3.16 | `sha256:b88c75c66b10777c8f6ab5f3a930cb20b805662da92c417d105023a0f236ff65` |
| 0.3.17 | `sha256:7d3fa25aa5d54beeef6db36b78772750d7283996a7f75ab650bf30adc6a3a602` |
