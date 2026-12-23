# Moonlet

Windows에서 지금 무엇이 CPU와 메모리를 많이 쓰는지, 그것이 평소에도 그만큼 쓰는 것인지 알려 주는 모니터입니다.

- `node.exe`를 한 덩어리로 보지 않고 저장소, worktree, 개발 서버별로 나눕니다.
- 도커 컨테이너의 CPU, 메모리, 네트워크, 디스크도 함께 기록합니다.
- 자리를 비운 동안에도 기록해서 언제 무엇이 바빴는지 나중에 볼 수 있습니다.
- 코딩 에이전트가 MCP로 조회할 수 있습니다. 읽기만 하고 아무것도 끄지 않습니다.
- 기록은 이 PC 밖으로 나가지 않습니다. 명령줄 원문은 저장하지 않습니다.

화면은 아직 만드는 중입니다. 지금은 수집기와 명령, MCP를 쓸 수 있습니다.

## 설치

Rust가 필요합니다.

```powershell
cargo build --release
powershell -ExecutionPolicy Bypass -File scripts\install.ps1
```

로그인할 때 수집기가 함께 시작하고, Claude Code가 있으면 MCP도 연결합니다. 관리자 권한은 필요 없습니다. 지울 때는 `-Uninstall`을 붙입니다.

## 명령

```text
moonlet now               지금 상태
moonlet events [시간]     최근에 평소와 달랐던 일
moonlet at 14:20          그 시각에 바빴던 것
moonlet task <이름>       그 작업이 보통 쓰는 양
moonlet history <이름>    시간에 따른 변화
```

한 시간쯤 기록이 쌓이면 평소와 비교하기 시작합니다.
