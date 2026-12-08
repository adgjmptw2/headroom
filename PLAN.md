# Headroom 계획

Claude Code · Codex · Antigravity(`agy`)의 요금제 한도(5시간 · 주간)를 **계정마다** 보여 주고, 지금 쓰는 속도로 언제 바닥나는지 예측하고, 작업을 어느 도구 · 모델 · 깊이로 돌릴지 추천하는 Windows 트레이 앱 + 명령줄 도구.

처음 기획: Neon(gemini-4-neon-high, 2026-12-07). 아래는 그 안에 공식 문서 확인 결과를 합친 것.

## 지키는 선

- 내 PC의 기록과 공식 통로만 읽는다. 로그인 정보 · 토큰 파일은 열지 않고, 문서에 없는 주소를 부르지 않고, 사용량을 재려고 모델에 요청을 보내지 않는다.
- 계정 = 공식 CLI로 로그인한 설정 폴더(`CLAUDE_CONFIG_DIR`, `CODEX_HOME`). Claude는 공식 문서 "Log in with multiple accounts"가 이 방식이다. `ANTHROPIC_API_KEY` 같은 환경 변수가 있으면 그것이 로그인보다 먼저라는 것도 화면에 알린다.
- 계정마다 따로 보여 준다. **계정 합계, 같은 회사 계정 자동 전환, 같은 회사 계정 동시 실행은 만들지 않는다.** 다른 회사 도구로 넘기라는 추천은 한다.
- 쉬는 계정은 마지막으로 잰 값 · 잰 시각 · 초기화 시각이 지났는지만 보여 준다. 서버에 묻지 않는다.
- 창이 뜨지 않는다(하위 프로세스는 모두 `CREATE_NO_WINDOW`). 가볍게 돈다. 게임(리그 오브 레전드 · 발로란트 · 이터널 리턴)이 켜져 있으면 무거운 일을 쉰다 — 프로세스 이름만 보고 핸들은 열지 않는다.
- 사용자 설정 파일을 몰래 고치지 않는다. 설치 단계는 무엇을 바꾸는지 보여 주고, 되돌리기가 있다.

## 한도를 읽는 곳

| 도구 | 통로 | 비고 |
|---|---|---|
| Claude Code | 상태줄 명령의 stdin JSON `rate_limits.five_hour` · `seven_day` (`used_percentage`, `resets_at`) | 공식 문서(statusline). Pro/Max에서 첫 응답 뒤에만 온다. 계정 폴더마다 상태줄을 켜야 한다 — `headroom setup claude`가 바꿀 내용을 보여 주고 켠다. 이미 쓰는 상태줄이 있으면 그 출력을 이어 붙인다 |
| Codex | `$CODEX_HOME/sessions/**/rollout-*.jsonl`의 `rate_limits` (`primary` = 5시간, `secondary` = 주간, `resets_at` 초) | `limit_id == "codex"`만. 최근 파일 끝부분만 읽는다 |
| agy | `agy usage --json` (공식 하위 명령, 토큰 0, 약 5초) | 창 없이, 5분 간격, 실패 뒤 2분 쉼, 45초 제한. `agy --help`(1.5.25)에 계정 선택 옵션이 없어 계정 1개 |

## 구조

- Rust. `headroom.exe`(명령줄, `--json`) + `headroom-tray.exe`(창 없는 트레이). 같은 라이브러리를 쓴다.
- 저장: `%LOCALAPPDATA%\headroom\` — 표본은 날짜별 JSONL(30일 보관), 최신 상태 `latest.json`(임시 파일 → 이름 바꾸기), 결정 기록 `decisions.jsonl`.
- `accounts.toml`: 사용자가 붙인 계정 이름 → 설정 폴더.

```
src/
  main.rs            명령줄: status · ingest · setup · route · next · verify · stats
  bin/tray.rs        트레이
  config.rs          accounts.toml, 기준값
  store.rs           표본 · latest.json · decisions.jsonl · 보관 기간
  collectors/        claude.rs(상태줄 입력) · codex.rs · agy.rs
  predict.rs         소진 예측
  router.rs          작업 배분 규칙
  verifier.rs        review-verifier `rv check --json` 연결
  game_guard.rs      게임 감지
tests/fixtures/      Codex 기록 · agy JSON · 상태줄 JSON · decisions 표본
```

## 예측

- (계정, 창, `resets_at`)마다 따로 계산 — 초기화되면 새로 시작.
- 최근 표본의 사용 속도(%/분, 최근일수록 무겁게, 5시간 창은 60분 · 주간 창은 12시간)로 `바닥나는 시각`을 내고 `resets_at`과 비교: "○시에 바닥" 또는 "초기화가 먼저(그때 ○%)".
- 신뢰도: 표본이 적거나 시간이 짧거나 변화가 없으면 "모름"/"낮음" — 그럴 땐 시각을 내지 않는다.
- `headroom stats --accuracy`: 지난 기록을 다시 돌려 예측이 얼마나 맞았는지(분 단위 오차) 신뢰도별로 낸다. README 숫자의 근거.

## 작업 배분

- `jev.py`의 `start` · `next` 규칙과 `astra.py`의 한도 기준(주간 70% · 5시간 85%)을 옮긴다.
- 입력: 할 일 · 파일 수 · 줄 수 · (선택) 계정. 출력: 기획 필요 여부, 깊이, 검수 방식, 도구 · 계정, 대신 쓸 다른 회사 도구, 이유. 종료 코드 0 = 그대로, 3 = 다른 회사 도구로 넘기라는 추천.
- Jev는 선택(`--use-jev`, `OPENCODE_API_KEY` 환경 변수만, 다른 프로그램의 로그인 파일은 안 읽음), 확신 0.75 미만이면 규칙대로.
- `headroom verify -- <rv 인자>`: `rv check --json`을 창 없이 돌리고 종료 코드(0/2/1)를 그대로 돌려주며 결과를 `decisions.jsonl`에 남긴다.

## 단계

| 단계 | 내용 | 완료 기준 |
|---|---|---|
| 0 | Rust 설치(D 드라이브, windows-gnu), 저장소 | 빌드 · 트레이 라이브러리 빌드 확인 ✔ |
| 1 | 수집 · 계정 · 저장 · `status --json` (3일) | Codex 표본 파일과 같은 값 / 상태줄 JSON 받아 25ms 안에 끝 / agy 창 없이 · 간격 지킴 / `setup claude`가 바꿀 내용을 보여 주고 되돌릴 수 있음 / 계정이 따로 나오고 잰 시각 · 초기화 지남 표시 ✔ |
| 2 | 예측 (2~3일) | 초기화 경계에서 튀지 않음 / 표본이 적으면 "모름" / 쉬는 계정에 0%를 지어내지 않음 / `stats --accuracy` ✔ |
| 3 | 배분 · 결정 기록 · rv 연결 (3일) | `jev.py` 규칙과 같은 결과 / 한도 넘으면 다른 회사로 추천(종료 코드 3), 같은 회사 계정 자동 전환 없음 / `verify`가 종료 코드 그대로 / `next` 안전 규칙 ✔ |
| 4 | 트레이 · 게임 감지 (3~4일) | 계정마다 한 줄 / 누르면 작은 창(닫으면 메모리 반환) / 게임 켜지면 agy 조회 쉼 / 콘솔 창이 한 번도 안 뜸 ✔ (패널 · 작업표시줄 막대 · 계정 탭 · 분석 창 · 자동 시작까지) |
| 5 | 실측 · README · CI · 공개 (2~3일) | 메모리 · CPU · 조회 시간 · 예측 오차 실측 / 읽는 파일 · 명령 목록과 Process Monitor로 토큰 파일을 안 여는지 확인하는 방법 / `astra.py`가 `headroom route --json`을 쓰는 예 / CI(fmt · clippy · test) ✔ (공개 여부는 따로) |

## 먼저 확인할 것

1. agy에 공식 계정 선택 방법이 있는지(`agy --help`, 공식 문서). 없으면 1개.
2. Claude 상태줄이 계정 폴더(`CLAUDE_CONFIG_DIR`)마다 따로 도는지, 이미 쓰는 상태줄과 이어 붙이기.
3. agy `/usage` JSON이 버전마다 바뀌는지 — 읽기 실패해도 마지막 값은 지우지 않는다.
4. 명령줄(콘솔)과 트레이(창 없음)를 exe 둘로 나눠 콘솔 깜빡임 없이.

## 만들지 않는 것

계정 합계 · 같은 회사 자동 전환 · 동시 실행, 토큰 읽기 · 서버 조회, 설정 몰래 고치기, review-verifier 다시 만들기, Electron/WebView, 비용(달러) 계산, 원격(SSH), 클라우드 동기화 · 원격 수집, macOS/Linux 트레이(1판).

## 개발 환경 (이 PC)

- Rust 1.100.1 stable `x86_64-pc-windows-gnu`, `RUSTUP_HOME=D:\rust\rustup`, `CARGO_HOME=D:\rust\cargo`.
- windows-gnu는 import 라이브러리를 GNU `dlltool`로 만든다 → MSYS2 ucrt64 binutils 2.47을 `D:\rust\mingw\bin`에 풀고(저장소 db의 SHA256 확인), `D:\rust\cargo\config.toml`에 `-Cdlltool=D:/rust/mingw/bin/dlltool.exe`.
