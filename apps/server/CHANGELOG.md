# Changelog

## [0.0.11](https://github.com/oscarbc96/parla/compare/server-v0.0.10...server-v0.0.11) (2026-12-26)


### Features

* **server:** keep a durable, typed action record for observers ([454098a](https://github.com/oscarbc96/parla/commit/454098a4b4e04093fb48d138ddb779f943682940))
* **server:** keep a durable, typed action record for observers ([#1030](https://github.com/oscarbc96/parla/issues/1030)) ([454098a](https://github.com/oscarbc96/parla/commit/454098a4b4e04093fb48d138ddb779f943682940))
* **server:** let a custom server build reuse the parla-server command line ([#1040](https://github.com/oscarbc96/parla/issues/1040)) ([40c9ae7](https://github.com/oscarbc96/parla/commit/40c9ae78e6e4db291704be8738e76c2a7edeac04))


### Fixes

* **server:** give the server pages Parla's design and flag sensitive permissions ([#1002](https://github.com/oscarbc96/parla/issues/1002)) ([cf5298e](https://github.com/oscarbc96/parla/commit/cf5298e2b22c7e4462a576d417bfc638939ef8be))
* **server:** message rules now apply to polls and to scheduled messages sent early ([#1005](https://github.com/oscarbc96/parla/issues/1005)) ([1a0185a](https://github.com/oscarbc96/parla/commit/1a0185a458582e1110139cd9d9de53a699671dcc))
* **server:** remove two end-to-end tasks that could not run ([#1045](https://github.com/oscarbc96/parla/issues/1045)) ([ebe3c13](https://github.com/oscarbc96/parla/commit/ebe3c139b4dd7d95e24bda968a774aca9a7dee5a))
* **server:** require the admin scope for every administration call ([#1038](https://github.com/oscarbc96/parla/issues/1038)) ([dc83c40](https://github.com/oscarbc96/parla/commit/dc83c40cb0cbebed703e4351172cef11a9b0fb6d))
* **server:** show threads and reactions on PostgreSQL 15 ([#1033](https://github.com/oscarbc96/parla/issues/1033)) ([e1b82ec](https://github.com/oscarbc96/parla/commit/e1b82ecbdbe7371a637427d76347fdb906af3d80))


### Docs

* **server:** correct the source paths and release status in the install guide ([#991](https://github.com/oscarbc96/parla/issues/991)) ([17514c7](https://github.com/oscarbc96/parla/commit/17514c787c9a26b382ebe71430d65be035f31aac))

## [0.0.10](https://github.com/oscarbc96/parla/compare/server-v0.0.9...server-v0.0.10) (2026-12-13)


### Fixes

* **server:** recover an encrypted call whose group no device can apply ([#583](https://github.com/oscarbc96/parla/issues/583)) ([d2f696c](https://github.com/oscarbc96/parla/commit/d2f696c8cc5a63d9adc7be7f4135032359bb0389))

## [0.0.9](https://github.com/oscarbc96/parla/compare/server-v0.0.1...server-v0.0.9) (2026-12-12)


### Fixes

* **server:** serve the guest call page on videocall-client 7 ([735d3f8](https://github.com/oscarbc96/parla/commit/735d3f8a0e15f3677998ddbb0898fea2a326254d))


### Chores

* **release:** keep desktop on 0.0.x ([4df2824](https://github.com/oscarbc96/parla/commit/4df282433ba8d6facdf9d9ec348704ebcd860198))

## 0.0.1 (2026-12-09)


### Features

* **calls:** show the guest call page in Spanish and Catalan ([#357](https://github.com/oscarbc96/parla/issues/357)) ([6313ba9](https://github.com/oscarbc96/parla/commit/6313ba95d930c254ba7e4f93cf4fee202a4ff1aa))
* **server:** add a shared member engine for encrypted relay calls ([#352](https://github.com/oscarbc96/parla/issues/352)) ([39e8501](https://github.com/oscarbc96/parla/commit/39e850197615f1777fe0afefe6c3b1f00903b14a))
* **server:** add Parla Server, a self-hosted server with calls, and its native provider ([#336](https://github.com/oscarbc96/parla/issues/336)) ([b391223](https://github.com/oscarbc96/parla/commit/b39122333e2ecf20b4d32cb0b55255c33d298be1))
* **server:** serve guest call links from the browser app ([#355](https://github.com/oscarbc96/parla/issues/355)) ([3e0c3aa](https://github.com/oscarbc96/parla/commit/3e0c3aa63cabd3b9b3a71040faec145d4dd7d074))
* **server:** serve the web client and accept browser sign-in ([#339](https://github.com/oscarbc96/parla/issues/339)) ([e24733a](https://github.com/oscarbc96/parla/commit/e24733ace2b6949c5f2e2c53621273a48c6696b4))
* **web:** add the browser app shell served at /app/ ([#341](https://github.com/oscarbc96/parla/issues/341)) ([3b73fd0](https://github.com/oscarbc96/parla/commit/3b73fd04dd95698797766f33ed50306ae23a5b2e))
* **web:** join and start calls from the browser ([#363](https://github.com/oscarbc96/parla/issues/363)) ([b12f79e](https://github.com/oscarbc96/parla/commit/b12f79e4d06bb2b253fff0b8bff115c13839c6b2))
* **web:** sign in, read and send from the browser app ([#342](https://github.com/oscarbc96/parla/issues/342)) ([bbd5c36](https://github.com/oscarbc96/parla/commit/bbd5c36550fbaabefa8ee90860378feadd27519e))


### Fixes

* **server:** deliver the last events before a forced disconnect ([#369](https://github.com/oscarbc96/parla/issues/369)) ([91dacb5](https://github.com/oscarbc96/parla/commit/91dacb5a9dd29d60686a5e78c45caf61b3c3dece))
* **server:** load guest call scripts only from the server's own files ([#368](https://github.com/oscarbc96/parla/issues/368)) ([ece5d57](https://github.com/oscarbc96/parla/commit/ece5d57a5127b1dff4b8289cae6121356279e518))

## Changelog
