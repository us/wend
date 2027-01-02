# Changelog

## [0.10.0](https://github.com/us/wend/compare/v0.9.0...v0.10.0) (2027-01-02)


### Features

* **sync:** upload compressed transcripts with --include-compressed ([03f1d5a](https://github.com/us/wend/commit/03f1d5af6b67c605226f9fad25406445b8634db8))


### Bug Fixes

* **resume:** ask the cloud for a session offloaded a second time ([69ac626](https://github.com/us/wend/commit/69ac6268389f8a935a8315d5be44b0c4b44ebbca))
* **scrub:** keep more names that only look like secrets ([7738821](https://github.com/us/wend/commit/773882117e432f33c7148476a961c81a0c669686))
* **scrub:** redact a signature that follows a time in base64 ([0cadd2d](https://github.com/us/wend/commit/0cadd2def61f6ac257262d72d991e63078943696))
* **sync:** keep the cloud's copy when an archive holds less ([fe5dee3](https://github.com/us/wend/commit/fe5dee385a999992e02c415033cf2497a5335de8))

## [0.9.0](https://github.com/us/wend/compare/v0.8.1...v0.9.0) (2027-01-02)


### Features

* **why:** find lines a shell command wrote, as likely ([fca4be2](https://github.com/us/wend/commit/fca4be2625bbf96f417424ba900b2a33d10db1ed))
* **why:** rank a command above an edit that may be elsewhere ([48b9a2b](https://github.com/us/wend/commit/48b9a2bede4f97ee43a77499cbc3a1b391246bc2))


### Bug Fixes

* count and suggest sessions, not subagents, after a search ([d4a6c67](https://github.com/us/wend/commit/d4a6c6785b2b43235effefc5ee01b3d1195e90a0))
* keep indexed subagents out of the session list ([c182d5a](https://github.com/us/wend/commit/c182d5aaf5956b9acb86472f5ec05299bddef99a))
* **scrub:** judge commands after a heredoc or a stray quote ([67d4742](https://github.com/us/wend/commit/67d4742f9ac5f5e4a59e2acd5cd36366f7c23f32))
* **scrub:** judge what a shell runs from a heredoc ([776fbbc](https://github.com/us/wend/commit/776fbbc60261856ff86d9a1dbc6715a2a00532d9))
* **scrub:** see secrets files that a Codex script reads ([c28a31e](https://github.com/us/wend/commit/c28a31e1997b0cff2c35dbea7070ccb0e5748cc3))

## [0.8.1](https://github.com/us/wend/compare/v0.8.0...v0.8.1) (2027-01-02)


### Bug Fixes

* **deps:** ship the fixed SQLite and url, drop the empty tui feature ([8cbc762](https://github.com/us/wend/commit/8cbc7625e49028a8cceee64c409d1ec36202aa4e))

## [0.8.0](https://github.com/us/wend/compare/v0.7.8...v0.8.0) (2027-01-02)


### Features

* **doctor:** count the sessions that only the index still holds ([579e628](https://github.com/us/wend/commit/579e6285cea0659110956212249cc7f44e80306b))
* **why:** find lines that a subagent wrote ([2cebf72](https://github.com/us/wend/commit/2cebf72c366cbc4bd15be298a821c12213d6cca4))


### Bug Fixes

* **index:** keep a doubled session that has a name of its own ([9991354](https://github.com/us/wend/commit/9991354554e96419cdb4a35479d8cc372f0de23f))
* **index:** read a linked project folder once ([833ffa7](https://github.com/us/wend/commit/833ffa744e5ce917e84e4480a209148698576655))
* **resume:** answer from the index when the cloud has no copy ([c197998](https://github.com/us/wend/commit/c197998975bfd2124376d9868329fb8012d6eb9f))
* **search:** count only typed messages as the user's ([a295452](https://github.com/us/wend/commit/a295452134936b5e0ab29fca989a3d64460620a7))
* **why:** confirm a subagent's line after its worktree is gone ([c77b9ff](https://github.com/us/wend/commit/c77b9ffd548509242c565e52b6eb29938d89b103))

## [0.7.8](https://github.com/us/wend/compare/v0.7.7...v0.7.8) (2027-01-02)


### Bug Fixes

* **cli:** ask git in the folder of the file ([9266336](https://github.com/us/wend/commit/9266336c9bf434ab3d5a3887098b955a32b07631))
* **cli:** say what is true about new files and compactions ([bcf0ee2](https://github.com/us/wend/commit/bcf0ee20534be09a914465f8ee05f1b7df157bde))
* **index:** read a message that holds half an emoji ([eac1a3a](https://github.com/us/wend/commit/eac1a3adb1828cdc1007a925c7f4605aa5d201fc))
* **scrub:** cover the Windows shells ([53d9ac4](https://github.com/us/wend/commit/53d9ac44b55b59c9969f1dd192e1d51863470762))
* **scrub:** judge a call that holds half an emoji ([18a789b](https://github.com/us/wend/commit/18a789b7f4f132c74d49726585ecdae70b7be266))
* **scrub:** keep back what either reading of a quote names ([150c980](https://github.com/us/wend/commit/150c980c4baff7676da8d0cb7fa6721c494e6982))
* **scrub:** know secrets files by their Windows paths ([915c7bc](https://github.com/us/wend/commit/915c7bc92b68a9827ed8d0d912cc6b858e2d5863))
* **scrub:** leave code with secret-like names as it is ([78b22a2](https://github.com/us/wend/commit/78b22a20d07291420767e788245845960c13c276))
* **search:** show every session that matches ([abc5b07](https://github.com/us/wend/commit/abc5b0777b5f7830b0aba4bd7d8a855d908abe3a))
* **sync:** leave a torn line out of the upload ([b753940](https://github.com/us/wend/commit/b753940721c1e554b8429f6b57f01455f093d159))
* **sync:** upload a session that has one broken byte ([040093a](https://github.com/us/wend/commit/040093a497aad5f2fa7b3dd308e0abb9a1492ab5))
* **team:** ask which team when two share a name ([4320f69](https://github.com/us/wend/commit/4320f698952738cba7a87ddd4b3038693d632a92))
* **team:** name the owner of each team that shares a name ([58720d0](https://github.com/us/wend/commit/58720d0b3c05a422302b2460324a6cd98f752d72))


### Performance

* **index:** write a session's messages in batches ([1252249](https://github.com/us/wend/commit/1252249b6c8279ffde684f3f8d80032f152e382c))
* **search:** cut excerpts only for the results you see ([e5fcb4b](https://github.com/us/wend/commit/e5fcb4bbeec6e77bdd4ed3e69af751f599258b86))

## [0.7.7](https://github.com/us/wend/compare/v0.7.6...v0.7.7) (2027-01-01)


### Bug Fixes

* drop secrets files from newer Claude Code records before upload ([f52f663](https://github.com/us/wend/commit/f52f6630a6c07cc47cb90085d7a6cb3bd29bae06))
* end quietly when the output is cut off ([48a2025](https://github.com/us/wend/commit/48a202582d35844c39cf47b06ca2b2d0c4b41392))
* keep diff lists as lists, and judge more ways to write a secrets file ([2f62ad3](https://github.com/us/wend/commit/2f62ad34921494b36a5801c8a62e2ad7985c286d))
* let wend offload delete only what a proven backup holds ([c7e0dd3](https://github.com/us/wend/commit/c7e0dd37509b1059808abc75e57381af393d851a))
* **update:** say what to do when GitHub refuses to answer ([69aa1b4](https://github.com/us/wend/commit/69aa1b4f0c9adf1e17fe073417f92602aba5ccb2))

## [0.7.6](https://github.com/us/wend/compare/v0.7.5...v0.7.6) (2027-01-01)


### Bug Fixes

* credit a line to its writer, not to whoever wrote it before ([1abc22c](https://github.com/us/wend/commit/1abc22c05af695ef53b9cd438260e1957ace98b1))
* find sessions where CLAUDE_CONFIG_DIR and CODEX_HOME put them ([3f8506b](https://github.com/us/wend/commit/3f8506b84c3cdd9c62581d58ed745511f68e4f02))
* show when a found session was and help after a miss ([5ff13a0](https://github.com/us/wend/commit/5ff13a0b95a2437a89e0bf619a35d636922a2181))
* **update:** install only a download that could be checked ([fb7945f](https://github.com/us/wend/commit/fb7945fb4a35de7caaefb8b8a1f9fe4b6304af43))

## [0.7.5](https://github.com/us/wend/compare/v0.7.4...v0.7.5) (2027-01-01)


### Bug Fixes

* keep messages a transcript has lost ([de0b613](https://github.com/us/wend/commit/de0b6132b74511cc73958e9504a46a824b2ae4db))

## [0.7.4](https://github.com/us/wend/compare/v0.7.3...v0.7.4) (2027-01-01)


### Bug Fixes

* never print a resume command that cannot work ([4496afc](https://github.com/us/wend/commit/4496afce0fc45c3e48b64a982715ad7f544555a5))

## [0.7.3](https://github.com/us/wend/compare/v0.7.2...v0.7.3) (2027-01-01)


### Bug Fixes

* print only typed messages in wend messages ([2dddb47](https://github.com/us/wend/commit/2dddb47364939dd46ca779d738781287b25bb4c0))

## [0.7.2](https://github.com/us/wend/compare/v0.7.1...v0.7.2) (2027-01-01)


### Bug Fixes

* drop secrets from more tool calls before upload ([bf343f3](https://github.com/us/wend/commit/bf343f321775d757e6ef4acfd77a5125081db1cf))
* find and show messages typed while the agent works ([74ec321](https://github.com/us/wend/commit/74ec3219fec21c405a393c6d577e258510f20ae1))
* read replies written by opencode 2.4.0 and later ([cf14ed2](https://github.com/us/wend/commit/cf14ed236f63c21c0e83fd344289de22477c7a7e))

## [0.7.1](https://github.com/us/wend/compare/v0.7.0...v0.7.1) (2026-12-27)


### Bug Fixes

* say when an invite is used, too old or mistyped ([990b577](https://github.com/us/wend/commit/990b577c571f85881827a901729cfa7884b7ee11))

## [0.7.0](https://github.com/us/wend/compare/v0.6.0...v0.7.0) (2026-12-27)


### Features

* set up the cloud and your SSH machines in one step ([b4d27e2](https://github.com/us/wend/commit/b4d27e269c344c209249c148657a083418b7035b))

## [0.6.0](https://github.com/us/wend/compare/v0.5.0...v0.6.0) (2026-12-26)


### Features

* share one session with your team, and add wend to your agents ([751e52c](https://github.com/us/wend/commit/751e52c5f0cbd272f594fbdb7e1efee12fc9ceb7))


### Bug Fixes

* run the plugin's hooks on a Windows checkout ([0bd47fa](https://github.com/us/wend/commit/0bd47fa766ef06781bad8bc77feffd8a0d05acaa))

## [0.5.0](https://github.com/us/wend/compare/v0.4.0...v0.5.0) (2026-12-26)


### Features

* install without sudo, on Windows and on Linux arm64 ([cd7dc9b](https://github.com/us/wend/commit/cd7dc9b7e9bd68ceaab4b184b936eddb1732f7d8))
* show your sessions on the first run, without `wend index` ([a410b9a](https://github.com/us/wend/commit/a410b9a173b6be9919c5becd24a127cbcbcc453e))


### Bug Fixes

* count half-embedded sessions as not searched by meaning ([9c098f8](https://github.com/us/wend/commit/9c098f8f1e3f664a34b913bfb01f8e59abc4ffc3))
* install on a Windows without the Visual C++ runtime ([8a42303](https://github.com/us/wend/commit/8a42303d9df569aef16cd8a38343b80b91abacda))
* let several wend processes update the index at once ([6829898](https://github.com/us/wend/commit/68298983e9f9c5eb6a26031d6f7e8cd067e08839))

## [0.4.0](https://github.com/us/wend/compare/v0.3.3...v0.4.0) (2026-12-26)


### Features

* index compressed Claude Code transcripts on request ([46e463a](https://github.com/us/wend/commit/46e463a21bfc264265e8f249096d029ec5e46c72))

## [0.3.3](https://github.com/us/wend/compare/v0.3.2...v0.3.3) (2026-12-26)


### Bug Fixes

* **cli:** stop pointing to the unimplemented export command ([cf5aaba](https://github.com/us/wend/commit/cf5aaba536299915a892d1c4ff5a0b4a202b952c))
* **core:** trace lines written in another worktree of the repository ([79dcac6](https://github.com/us/wend/commit/79dcac6aafc9cf1fc479e958fa7561971c16038e))

## [0.3.2](https://github.com/us/wend/compare/v0.3.1...v0.3.2) (2026-12-22)


### Bug Fixes

* **core:** end a long session title after a whole word ([c608c22](https://github.com/us/wend/commit/c608c220276317fd013035994dbe2b1c2f44871b))

## [0.3.1](https://github.com/us/wend/compare/v0.3.0...v0.3.1) (2026-12-22)


### Bug Fixes

* **core:** name untitled sessions by their first typed prompt ([d7f5079](https://github.com/us/wend/commit/d7f5079eed45d4e4439ce075cf83cc22a7aff498))

## [0.3.0](https://github.com/us/wend/compare/v0.2.0...v0.3.0) (2026-12-03)


### Features

* **cloud:** scrub secrets and sync sessions to wend cloud ([df0687d](https://github.com/us/wend/commit/df0687d76603b216625b6ea9a6083e23bde94586))
* **cloud:** share a project folder that is not a git repository ([832b95e](https://github.com/us/wend/commit/832b95ed8c88639b40cce7ed85fcc480989c0bfe))
* **cloud:** sync every agent source and offload safely ([6630e8a](https://github.com/us/wend/commit/6630e8ace7f3a05aaca8551a541c4b77d3024cb4))
* **cloud:** teams, sharing, team search and forks ([7f3c583](https://github.com/us/wend/commit/7f3c5833c3b1e1e954259aa2018a8768afedf0d9))
* **cloud:** wend web, wend devices, and confirming the account on login ([472c081](https://github.com/us/wend/commit/472c081ade607d4688a748a75b7bb47acef3d31e))
* **index:** index subagent transcripts with --include-subagents ([6630e8a](https://github.com/us/wend/commit/6630e8ace7f3a05aaca8551a541c4b77d3024cb4))
* **remote:** normalize git remotes to one canonical form ([7f3c583](https://github.com/us/wend/commit/7f3c5833c3b1e1e954259aa2018a8768afedf0d9))
* **search:** add --project and --since filters and a 30-day recency boost ([6630e8a](https://github.com/us/wend/commit/6630e8ace7f3a05aaca8551a541c4b77d3024cb4))
* **search:** filter by session file paths and expose tier and score ([7f3c583](https://github.com/us/wend/commit/7f3c5833c3b1e1e954259aa2018a8768afedf0d9))
* **search:** match any query term in message bodies ([144f9c5](https://github.com/us/wend/commit/144f9c5af91539ce95770afb0c0c9ff8c22d0781))
* **why:** find the agent session that wrote a line ([27a75b0](https://github.com/us/wend/commit/27a75b08d7918c343c413accdffa06ce5ba3f3b9))


### Bug Fixes

* **cli:** drop em dashes from output and help text ([0c3dfeb](https://github.com/us/wend/commit/0c3dfeb2e9f5ea0362e9fe02ce7f9df402c85634))
* **cli:** never print a user-chosen value as shell code in a command line ([0406800](https://github.com/us/wend/commit/0406800ee9a54e78f21c753557e89c2b1bba71b4))
* **cloud:** keep agents from widening what you share ([39b2a25](https://github.com/us/wend/commit/39b2a252813493779f142ccbadb4e9a52060e9f4))
* **cloud:** require an explicit server instead of a default URL ([227269e](https://github.com/us/wend/commit/227269e55fa703d15fed39573e6b760f032f9ca2))
* **codex:** index and sync rollouts Codex compressed to .jsonl.zst ([6630e8a](https://github.com/us/wend/commit/6630e8ace7f3a05aaca8551a541c4b77d3024cb4))
* **index:** read Claude Code isMeta and backfill it in place ([bf2886c](https://github.com/us/wend/commit/bf2886c66100899d09cceb2166840b30d0ba1892))
* **index:** remove a deleted session's text from the index file ([1eef9a7](https://github.com/us/wend/commit/1eef9a721d1fdaa2e6acfee2135dadc13a824fd0))
* **opencode:** read the v2 session schema ([6630e8a](https://github.com/us/wend/commit/6630e8ace7f3a05aaca8551a541c4b77d3024cb4))
* **search:** apply every filter in --live and --semantic ([9c70fea](https://github.com/us/wend/commit/9c70feae9dd1b133f0c35a051e8cd6e38b91195a))
* **sync:** keep the fork ledger and remote paths working on Windows ([14977f0](https://github.com/us/wend/commit/14977f09e4f76eb8a8e3803df3183b0496948f43))
* **sync:** match the cloud's 512 MiB cap and show unindexed sessions ([8dc15c6](https://github.com/us/wend/commit/8dc15c6692d6b6120dfc5a92a97060e4da67750c))
* **update:** retry running a just-written binary on ETXTBSY ([1bfddae](https://github.com/us/wend/commit/1bfddae7a585326f27c75b2757f829622f76eafb))
* **why:** hash the checkout root as agents write absolute paths ([be7831c](https://github.com/us/wend/commit/be7831c8669d6dc383e14d624ddf7fdcbc35fd4c))

## [0.2.0](https://github.com/us/wend/compare/v0.1.0...v0.2.0) (2026-09-30)


### Features

* add multi-source history, live search and self-update ([1880291](https://github.com/us/wend/commit/18802910bfa35ae66a68aa497b9d07c3a9b57dab))
* **cli:** add --role filter and messages command ([96900ec](https://github.com/us/wend/commit/96900ec95b46425061f1a2e99ce79d39bd8e4269))
* **embed:** add Azure OpenAI backend and situation-based case recall ([4cf53ad](https://github.com/us/wend/commit/4cf53ad546e6b956a8f6b6b9f5b824f63c842442))
* **plugin:** add profile and skill-forge skills ([ebefe28](https://github.com/us/wend/commit/ebefe28b685674a762ce1e98e31646b8f79dac17))
* **recap:** surface what a session was for and what it left open ([17d6d24](https://github.com/us/wend/commit/17d6d24c298f4b6b310ed63a1315f083461dd501))


### Bug Fixes

* **ci:** accept static-pie as static for musl binary check ([150b34a](https://github.com/us/wend/commit/150b34aec57cb17f789aaa66c244eff28afa5f03))
* **cli:** gate unix-only test imports in update tests ([eb0f940](https://github.com/us/wend/commit/eb0f9404b682ce97ba1fd39e54eb7779e73e54de))

## 0.1.0 (2026-06-18)


### ⚠ BREAKING CHANGES

* binary, command, env vars, and data dir are renamed.

### Features

* **cli:** S3 show/resume/name + session-grouped search ([38d4334](https://github.com/us/wend/commit/38d433409923d150eb28cc8bc71254e993a86b19))
* **cli:** show --range/--count + numbered messages + always show total ([9abc7ca](https://github.com/us/wend/commit/9abc7cae9842289b42d342266c2c68a21b270d56))
* **embed:** S7 semantic search (opt-in Candle, hybrid RRF) ([6d0699f](https://github.com/us/wend/commit/6d0699ff49bf2453485541b69020be75ab812374))
* **parser:** S1 jsonl parser — content flattening, routing, fixtures, golden tests ([510759e](https://github.com/us/wend/commit/510759e66454c6cbd5bc59397679a80118b7c2ff))
* **plugin:** S8 Claude Code plugin + README ([e9540e7](https://github.com/us/wend/commit/e9540e71a4237017113d4e8aaf64b3ad06be84d3))
* **recover:** S4 compaction recovery (the wedge) ([768974b](https://github.com/us/wend/commit/768974ba608174ce25217c3064be4bef7d6bc528))
* **release:** S6 cross-platform release pipeline ([539748e](https://github.com/us/wend/commit/539748e8fe51d373b87c86a6fe92cdd0e9d035d1))
* **store,index:** S2 SQLite index + FTS search ([39761f0](https://github.com/us/wend/commit/39761f0c90072155be0df82a082081fbebaa91a0))
* **topology:** S5 tree — worktree/session topology ([292bdb9](https://github.com/us/wend/commit/292bdb9661e9ac016ccd7a2f04f50d3b3bc4e116))


### Bug Fixes

* address 10-user QA findings ([df04d8f](https://github.com/us/wend/commit/df04d8f6f5c30c63d66861f9ab6c261ed4853370))
* **embed:** cap embedding threads so it doesn't pin the whole machine ([a59012a](https://github.com/us/wend/commit/a59012a8a39ddbce4543b14f59351c050a657612))
* **store:** make v3 migration idempotent for partially-present chunk tables ([977cce5](https://github.com/us/wend/commit/977cce58981088803bf4b10e1fca8ecdc040793a))


### Performance

* **embed:** chunk-level semantic via fastembed/ort — ~40h → ~10min ([ea661df](https://github.com/us/wend/commit/ea661dffc396588b7b47f96027694f4aa74d4397))


### Code Refactoring

* rename project recall -&gt; wend ([7abbea0](https://github.com/us/wend/commit/7abbea081f4808eaba465ba20a47aa3dceeb3af2))


### Miscellaneous

* release 0.1.0 ([9e42292](https://github.com/us/wend/commit/9e422929018b36112e798a4bbb44ec6d7ba0a629))
