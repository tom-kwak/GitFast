# 릴리스

1. `Cargo.toml`의 workspace 버전을 올리고 `Cargo.lock`도 갱신합니다.
2. `docs/release-notes/<version>.md`를 씁니다(영어).
3. **전체 UI 스윕을 로컬에서 돌립니다**: `tools/sweep/run.sh --all`(`cargo test -p gf-app -- --ignored sweep_`와 같습니다). 릴리스할 `develop`의 커밋에서 돌리고, 하나라도 실패하면 릴리스하지 않습니다. release workflow는 스윕을 돌리지 않으므로 이 단계가 유일한 확인입니다.
4. 릴리스 변경을 `develop`에서 `main`으로 merge합니다.
5. merge 커밋에 workspace 버전으로 태그를 달고, `main`과 태그를 함께 푸시합니다.

```bash
git tag release-0.0.16 main
git push --atomic origin main release-0.0.16
```

[release workflow](../.github/workflows/release.yml)가 태그된 커밋을 검증(fmt·clippy·test)하고, macOS·Windows 패키지를 릴리스 노트와 함께 게시합니다. 버전에 `-rc.1` 같은 접미사를 붙이면 별도 설치 스크립트를 가진 프리릴리스가 됩니다.

사용자에게 보이는 기능이 바뀌었으면 README의 기능·성능 섹션도 같은 릴리스에서 고칩니다. 수치에는 출처와 측정 조건을 붙입니다(AGENTS.md "문서 갱신").
