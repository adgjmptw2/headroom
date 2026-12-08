# Headroom

Claude Code · Codex · Antigravity(`agy`) · OpenCode Go의 요금제 한도(5시간 · 주간)를 **계정마다** 보여 주고, 지금 속도면 언제 바닥나는지 예측하고, 다음 작업을 어느 회사 도구로 돌릴지 정해 주는 Windows 트레이 앱 + 명령줄 도구입니다.

![분석 창: 계정 카드와 계정별 선, 예측 점선](docs/analysis.png)

- 내 PC의 기록과 각 회사의 공식 통로만 읽습니다. 로그인 토큰 파일은 열지 않고, 사용량을 재려고 모델에 요청을 보내지 않습니다.
- 계정은 하나씩 따로 보여 줍니다. 계정 합계도, 같은 회사 계정 자동 전환도 없습니다.
- 콘솔 창이 한 번도 뜨지 않습니다. 게임이나 전체 화면 앱이 켜져 있으면 화면에서 비켜 줍니다.

## 화면

| 트레이 패널 | 계정 탭 |
|---|---|
| ![사용량 패널](docs/panel-rings.png) | ![계정 탭](docs/accounts.png) |

작업표시줄 위 막대: ![작업표시줄 막대](docs/strip.png)

- **트레이 아이콘**: 지금 쓰는 계정 중 가장 높은 5시간 사용률을 숫자로 보여 줍니다. 색은 60% · 85%에서 바뀝니다.
- **패널**(왼쪽 클릭): 도구마다 5시간 · 주간 사용률과 초기화까지 남은 시간이 나옵니다. 스타일은 슬레이트 · 링 · 도트 · 터미널 네 가지이고, 밝게/어둡게를 고를 수 있습니다.
- **계정 탭**: 계정마다 이름을 붙이거나 숨깁니다.
  - "+ 폴더"로 Claude · Codex 설정 폴더를 추가합니다.
  - "명령 복사"는 그 폴더로 로그인하는 명령을 클립보드에 넣기만 하고, 실행하지는 않습니다.
  - Claude 상태줄을 연결하거나 해제합니다. 확인을 받고, 원래 설정은 백업합니다.
- **분석 창**(패널의 차트 버튼, 트레이 메뉴 "분석 창")
  - 계정 카드를 누르면 선을 켜고 끕니다. Ctrl+클릭하면 그 계정만 봅니다.
  - 계정마다 색이 다릅니다. 5시간은 실선, 주간은 점선이고, 앞으로의 예측은 현재 선 뒤의 점선으로 그립니다.
  - 드래그로 확대, 휠로 확대·축소, 아래 막대로 30일 범위를 옮기고, 더블클릭하면 원래대로 돌아갑니다.
- **Claude Code 상태줄**: `5h/7d · Claude 82/39% (14:41 바닥) · GPT 44/44% · Gemini 27/32%`

## 설치

Windows 10/11, [Rust](https://rustup.rs/) 1.89 이상이 필요합니다.

```
cargo install --path .
headroom setup claude            # 바꿀 내용만 보여 줌
headroom setup claude --apply    # Claude Code 상태줄을 headroom에 연결 (원본은 settings.json.headroom-backup)
headroom tray                    # 트레이 아이콘 켜기
headroom autostart on            # Windows에 로그인하면 트레이가 켜짐 (설정 탭에서도)
```

계정이 여러 개면 `%LOCALAPPDATA%\headroom\accounts.toml`에 적거나, 트레이 계정 탭의 "+ 폴더"로 추가합니다.

```toml
[[claude]]
name = "work"
dir = "D:/claude-work"      # CLAUDE_CONFIG_DIR=D:/claude-work claude 로 로그인한 폴더

[[codex]]
name = "main"
dir = "~/.codex"
```

한 폴더에서 `/login`으로 계정을 바꿔 써도 됩니다. 로그인마다 따로 기록합니다.

## 명령

| 명령 | 하는 일 |
|---|---|
| `headroom status [--json] [--offline] [--refresh]` | 계정마다 한도와 예측 |
| `headroom statusline` | Claude Code 상태줄(표준 입력의 JSON을 받아 한 줄 출력) |
| `headroom scan` | 새 값만 읽고 저장 |
| `headroom stats --accuracy` | 지난 기록으로 예측이 얼마나 맞았는지 |
| `headroom route --task "…" [--files N] [--lines N] [--json]` | 작업에 기획이 필요한지, 깊이, 검수 방식, 그 도구에 여유가 있는지. 여유가 없으면 다른 회사 도구를 추천하고 종료 코드 3 |
| `headroom next --round N --tests pass\|fail --confirmed N …` | 검수 뒤 다시 고칠지, 사람에게 물을지, 끝낼지 (고치기는 최대 2회) |
| `headroom verify -- <rv check 인자>` | [review-verifier](https://github.com/adgjmptw2/review-verifier)의 `rv check`를 창 없이 돌리고 종료 코드를 그대로 돌려줌 |
| `headroom setup claude [--apply\|--undo]` | Claude Code 상태줄 연결 · 되돌리기 |
| `headroom tray` · `headroom autostart on\|off` · `headroom config` | 트레이, 자동 시작, 경로 보기 |

`route`의 판단은 매일 쓰는 개발 흐름 스크립트(`jev.py`)의 규칙을 그대로 옮긴 것입니다.
- 위험한 말(보안 · 마이그레이션 · 동시성 …)이 있거나 파일 5개 · 300줄 이상이면 기획을 먼저 합니다.
- 위험하고 크면 xhigh 깊이로 하고, 검수도 두 회사 모델로 교차합니다.
- 검수 도구 계정이 주간 70% 또는 5시간 85% 이상이면 다른 회사 도구로 넘깁니다. 같은 회사의 다른 계정으로는 넘기지 않습니다.
- 모든 판단은 `%LOCALAPPDATA%\headroom\decisions.jsonl`에 남습니다.

예:

```
$ headroom route --task "DB 스키마 마이그레이션" --files 6 --lines 400
기획 필요 · 깊이 xhigh/xhigh · 검수 astra+neon
GPT · default — 5시간 20% · 주간 72% → 넘음: 주간 72% (기준 70%)
대신: Gemini · ab…1@gmail.com — 5시간 6% · 주간 30%
$ echo $?
3
```

## 읽는 것 · 읽지 않는 것

| 도구 | 읽는 것 |
|---|---|
| Claude Code | 상태줄 명령이 받는 JSON(`rate_limits`)과, 계정을 구분하려고 설정 폴더의 `.claude.json` 중 `oauthAccount`의 계정 id · 메일만 읽습니다. 메일은 해시와 가린 라벨(`ab…1@gmail.com`)로만 저장합니다. |
| Codex | `$CODEX_HOME/sessions`의 실행 기록 중 `rate_limits` |
| Antigravity | 공식 `agy usage --json`을 창 없이, 자동 업데이트를 끈 채 실행합니다. 어느 계정인지는 그 실행이 남긴 agy 로그에서 읽습니다. 게임 중에는 쉽니다. |
| OpenCode Go | OpenCode 로그인 파일의 `opencode-go` 항목 키만 읽어 opencode.ai의 사용량 주소로만 보냅니다. 키는 출력 · 기록하지 않습니다. |

`.credentials.json`, Codex `auth.json`, OS 키체인은 열지 않습니다. 확인하려면 [Process Monitor](https://learn.microsoft.com/sysinternals/downloads/procmon)에서 필터를 `Process Name begins with headroom`, `Path contains credentials` (또는 `auth.json`)으로 걸고 하루 써 보면 됩니다. 아무 줄도 나오지 않아야 합니다.

## 잰 값

이 PC(Windows 10 19045)에서 잰 값입니다.

| 항목 | 값 |
|---|---|
| 트레이 메모리(USS) · 쉬는 동안 CPU | 1.6 MB · 30초에 0.05~0.08초 |
| 상태줄 한 번 | 19 ms |
| 분석 창: 30일 기록(5.1만 줄) 읽기 · 한 번 그리기 | 54 ms · 1.2 ms (release) |
| 분석 창 열린 동안 · 닫은 뒤 | +2.4 MB · 원래대로 (5번 열고 닫아도 GDI 개체 수 그대로) |
| 예측 정확도(`stats --accuracy`, 기록 이틀치) | 5시간 창 "초기화 때 %" 오차 중앙값 0.0%p · 평균 4.8%p (신뢰 높음 35건) |

## 만든 방식

계획 → 코딩 → 검수 → 고치기를 모델 여럿이 나눠 맡았습니다.
- 계획: Gemini(Neon)
- 코딩: Claude
- 검수: GPT(Astra)와 Gemini의 교차 검수. 지적은 코드에서 직접 확인한 것만 반영했습니다.
- 고치기: 기능마다 최대 2회

진행 기록은 [PLAN.md](PLAN.md)에 있습니다.

## 한계

- Windows 전용입니다.
- Claude 한도는 Claude Code가 답할 때 상태줄로만 들어옵니다(Pro/Max). 웹이나 앱에서 쓴 양은 다음 답 때 반영됩니다.
- 예측은 최근 속도가 이어진다는 가정이고, 보장이 아닙니다. 근거가 모자라면 예측을 내지 않습니다.

MIT 라이선스.
