# 참고 프로젝트 분석

2026-12-24에 공개 저장소의 소스를 읽고 정리했다. 받은 코드는 빌드하거나 실행하지 않았다. 따라서 성능 수치는 Moonlet에서 잰 값이 아니다.

근거의 종류는 이렇게 구분한다.

- **[코드]** 저장소의 소스에서 확인했다. 뒤에 `저장소/파일 경로`를 적는다.
- **[문서]** 공식 문서나 이슈에서 확인했다.
- **[추측]** 확인하지 못했다. 만들 때 시험해야 한다.

## 추천 조합

| 부분 | 쓸 것 | 이유 |
|---|---|---|
| 프로세스 CPU·메모리 | `windows` crate로 `NtQuerySystemInformation` 직접 호출 | 호출 한 번으로 모든 프로세스의 CPU 시간, 비공개 작업 집합, 부모 PID, I/O를 읽는다. `sysinfo`는 작업 관리자와 같은 기준의 메모리를 주지 않는다. |
| 명령줄, 작업 폴더, 전체 메모리·디스크·네트워크 | `sysinfo` 0.40 | 이미 구현되어 있고 MIT다. 명령줄과 작업 폴더는 새 프로세스에서만 읽고 저장해 둔다. |
| GPU | `windows` crate로 PDH 카운터 읽기 | 관리자 권한 없이 제조사와 상관없이 전체와 프로세스별 값을 얻는다. |
| 열린 포트 | `listeners` 0.6 | 권한 없이 PID별 포트를 준다. 목록을 펼쳤을 때만 읽는다. |
| 도커 | `bollard` 0.22(`pipe` 기능만)와 `tokio` | Windows의 이름 있는 파이프를 지원하고, `docker` 명령을 매번 실행하지 않아도 된다. |
| 화면 | `eframe`/`egui` 0.38, 렌더러는 `glow` | 같은 버전으로 만든 투명 위젯 Rigvane이 있다. Windows 투명 창은 `wgpu`보다 `glow`에서 잘 된다는 보고가 있다. |
| 창 보정 | Rigvane의 Win32 처리(MIT)를 고지와 함께 참고 | egui 설정만으로는 테두리와 검은 배경 문제가 남는다. |
| 트레이 | `tray-icon` 0.29 | 탐색기가 다시 시작되면 아이콘을 다시 등록한다. |
| 단축키 | `global-hotkey` 0.11 | 클릭 통과 중에는 창을 누를 수 없으므로, 통과를 끌 전역 단축키가 필요하다. |
| 뒤 흐림 | 처음에는 넣지 않는다. 나중에 `window-vibrancy` 0.9를 시험한다. | 테두리 없는 투명 egui 창에서 되는 사례를 찾지 못했다. |

가장 먼저 읽을 저장소는 **Rigvane**이다. egui 0.38로 만든 투명 위젯이고, MIT라 코드를 가져올 수 있다.

## 계획에 영향을 주는 발견

1. **프로세스별 네트워크 사용량은 관리자 권한 없이 구할 수 없다.** 전체 속도만 보여 주거나 이 항목을 빼야 한다.
2. **창 뒤 흐림에 기대면 안 된다.** egui에는 그 기능이 없다. 시안은 흐림 없이 반투명 단색 배경만으로도 글자가 읽혀야 한다.
3. **창의 투명 여부는 만들 때 정해진다.** 한 창으로 세 크기를 쓰려면 늘 투명 창으로 만들고, 큰 크기에서는 불투명 배경을 직접 그린다. 큰 크기만 별도 창으로 여는 방법도 있다.
4. **egui 설정만으로는 위젯 창이 완성되지 않는다.** Win32 보정 코드가 필요하다.
5. **도커 컨테이너는 Windows 프로세스 목록에 나오지 않는다.** 화면에 별도 구역을 둬야 한다.
6. **「디스크」의 뜻을 정해야 한다.** 프로세스별로 쉽게 얻는 값에는 파일 외의 I/O도 섞인다.

## 1. 프로세스별 CPU와 메모리

### CPU

작업 관리자와 비교할 식은 다음과 같다.

```text
CPU % = (프로세스 CPU 시간 증가량) / (실제 경과 시간 × 논리 프로세서 수) × 100
```

- **[문서]** Windows 11 25H2 안내에 따르면 작업 관리자는 모든 화면에서 이 표준 방식을 쓴다. 예전 값은 「CPU Utility」라는 선택 열로 남아 있다. 오래된 Windows에서는 첫 화면의 숫자가 다를 수 있다.
- **[코드]** `sysinfo`의 `cpu_usage()`는 코어 하나를 100%로 센다. 논리 프로세서 수로 나눠야 한다. `bottom/src/collection/processes/windows.rs`도 이렇게 한다.
- **[코드]** System Informer와 Argus는 CPU 사이클로도 계산한다(`systeminformer/SystemInformer/procprv.c`, `Argus/crates/argus-core/src/process/rates.rs`). 짧게 실행된 작업을 더 잘 잡지만 복잡하다. 첫 버전에는 시간 방식을 권한다.
- 첫 표본에는 비교할 값이 없다. 0%가 아니라 「값 없음」으로 표시한다.

### 메모리

작업 관리자의 「메모리」는 **비공개 작업 집합**이다. 다른 프로세스와 공유하는 메모리를 뺀 값이다.

- **[코드]** `sysinfo`의 `memory()`는 공유 메모리를 포함한 작업 집합이고, `virtual_memory()`는 커밋 크기다(`sysinfo/src/windows/process.rs`). 둘 다 작업 관리자의 기본 값과 다르다.
- **[코드]** 필요한 값은 `SYSTEM_PROCESS_INFORMATION`의 `WorkingSetPrivateSize`에 있다(`systeminformer/phnt/include/ntexapi.h`). `tmop/src/process/mod.rs`도 이것을 작업 관리자의 값으로 설명한다.

### 수백 개를 1초마다 읽는 방법

**[코드]** `sysinfo`는 프로세스마다 핸들을 열고 여러 API를 부른다. 열 수 없는 보호된 프로세스는 CPU와 메모리가 0으로 나온다. `NtQuerySystemInformation(SystemProcessInformation)`은 한 번에 전부 돌려주고, 보호된 프로세스도 포함한다.

- 버퍼는 다시 쓴다.
- 프로세스는 PID만이 아니라 **(PID, 생성 시각)**으로 구분한다. Windows는 PID를 다시 쓴다.
- 경로와 명령줄은 새 프로세스에서 한 번만 읽고, 프로세스가 끝나면 지운다.

**[문서]** Argus는 프로세스 약 590개를 한 번 읽어 정리하는 데 약 8ms가 걸렸다고 적었다. 노트북용 i5-13500HX에서 Argus가 직접 잰 값이다.

이 구조체는 공식 문서에 일부만 나와 있어 바뀔 수 있다. 돌려받은 크기와 오프셋을 검사하고, 실패하면 `sysinfo`로 바꾸는 길을 두는 편이 안전하다.

## 2. GPU, 디스크, 네트워크

관리자 권한 없이 얻을 수 있는 범위는 다음과 같다.

| 항목 | 전체 | 프로세스별 |
|---|---|---|
| GPU 사용률·메모리 | 가능 | 가능 |
| 디스크 | 가능 | I/O 합계는 가능. 순수 디스크 값은 Windows 11 24H2부터 가능 |
| 네트워크 | 가능 | **불가능** |

### GPU

- **[코드]** PDH 카운터 `\GPU Engine(*)\Utilization Percentage`를 와일드카드 하나로 읽는다. 인스턴스 이름에 PID, 어댑터, 엔진이 들어 있다(`rigvane/app/src/gpu.rs`, `Pane/src/metrics/gpu/pdh.rs`).
- **[코드]** GPU에는 3D, 복사, 영상 처리 같은 엔진이 따로 있다. 모두 더하면 100%를 넘을 수 있으므로, 엔진별로 합친 뒤 가장 바쁜 엔진의 값을 쓴다. `sysinfo`는 엔진 값을 모두 더하고 프로세스마다 카운터를 따로 만든다.
- **[코드]** 프로세스별 GPU 메모리는 `\GPU Process Memory(*)`에서 읽는다. Argus 문서는 일부 드라이버에서 `Dedicated Usage`가 잘못 쌓인다고 설명하고 `Local Usage`를 쓴다.

### 디스크

- **[코드]** 전체 읽기·쓰기 속도는 `sysinfo`로 얻는다(`sysinfo/src/windows/disk.rs`).
- **[코드]** 프로세스별 `ReadTransferCount`와 `WriteTransferCount`는 1번의 호출에 함께 들어 있다. 다만 파이프와 네트워크 등 다른 I/O도 섞이므로 화면에는 「디스크」가 아니라 「I/O」라고 적는 편이 정확하다.
- **[코드]** Windows 11 24H2(빌드 26100)부터는 같은 응답의 끝부분에 순수 디스크 바이트가 있다(`Argus/crates/argus-core/src/disk_process.rs`). 문서화되지 않은 배치라 바뀔 수 있다.

### 네트워크

- **[코드]** 전체 속도는 `sysinfo`의 `Networks`로 얻는다. VPN이나 WSL의 가상 어댑터를 그대로 더하면 같은 통신을 두 번 셀 수 있다. Rigvane은 이름으로 가상 어댑터를 뺀다(`rigvane/app/src/net.rs`).
- **[코드]** 프로세스별 값은 ETW나 `SetPerTcpConnectionEStats`가 필요하고, 둘 다 관리자 권한을 요구한다. `tmop/src/process/netio.rs`가 이유를 설명하고, `systeminformer/plugins/ExtendedTools/etwmon.c`도 권한 상승을 확인한다. Argus와 Rigvane은 별도의 권한 있는 서비스를 쓴다.

## 3. 명령줄, 작업 폴더, 부모, 포트

| 정보 | 방법 | 근거 [코드] |
|---|---|---|
| 명령줄 | `NtQueryInformationProcess(ProcessCommandLineInformation)` | `sysinfo/src/windows/process.rs`, `tmop/src/process/win.rs` |
| 작업 폴더 | 대상 프로세스의 PEB를 `ReadProcessMemory`로 읽음 | `sysinfo/src/windows/process.rs`, `systeminformer/phlib/nativeprocess.c` |
| 부모 | 프로세스 목록의 `InheritedFromUniqueProcessId` | `systeminformer/phnt/include/ntexapi.h` |
| 열린 포트 | `GetExtendedTcpTable`을 IPv4와 IPv6에 각각 호출 | `Argus/crates/argus-core/src/connections.rs`, `neohtop/src-tauri/src/monitoring/port_monitor.rs` |

- 같은 사용자로 실행한 일반 `node.exe`는 관리자 권한 없이 모두 읽을 수 있다. 관리자로 실행한 서버의 작업 폴더는 읽지 못한다.
- 부모가 끝난 뒤 그 PID를 다른 프로세스가 쓸 수 있다. **부모의 생성 시각이 자식보다 늦으면 부모로 인정하지 않는다**(`tmop/src/process/tree.rs`).
- 환경 변수도 같은 방법으로 읽을 수 있지만 비밀 값이 들어 있을 수 있다. 읽지 않는 것을 권한다.

### `node.exe`를 묶기에 충분한가

정보는 충분하다. 읽은 프로젝트에서 worktree별로 묶는 기능은 찾지 못했으므로 묶는 규칙은 직접 만들어야 한다. 아래 순서는 제안이며 **[추측]**이다.

1. 작업 폴더에서 위로 올라가며 `.git` 폴더나 파일을 찾는다. 그 위치가 worktree의 루트다. worktree에서는 `.git`이 파일일 수 있다.
2. 가장 가까운 `package.json`의 이름으로 앱을 구분한다.
3. 부모를 따라 올라가 같은 서버가 만든 자식 프로세스를 묶는다.
4. 묶음 안의 프로세스가 연 포트를 이름 옆에 붙인다.
5. 작업 폴더를 읽지 못하면 명령줄 안의 경로를 쓰고, 그것도 없으면 「분류 안 됨」으로 둔다.

작업 폴더는 실행 중에 바뀔 수 있으므로 가끔 다시 읽는다. 명령줄에는 토큰이 들어 있을 수 있으므로 기록 파일에 남기지 않는다.

## 4. 도커 컨테이너

### 값을 얻는 방법

**[코드]** `bollard`의 `connect_with_named_pipe_defaults()`는 Docker CLI의 설정을 따르고, 없으면 `//./pipe/docker_engine`에 연결한다(`bollard/src/docker.rs`). 엔진이 오래됐을 때를 위해 `negotiate_version()`도 부른다(`tmop/src/docker/client.rs`).

| 방식 | 동작 | 맞는 경우 |
|---|---|---|
| `stream=true` | 엔진이 컨테이너마다 1초 간격으로 계속 보낸다. | 컨테이너 하나를 자세히 볼 때 |
| `stream=false` | 표본 두 개를 기다리므로 늦게 돌아온다. | 권하지 않음 |
| `stream=false&one_shot=true` | 표본 하나를 바로 돌려준다. 이전 값은 우리가 보관한다. | 여러 컨테이너의 목록 |

세 방식의 차이는 Docker 엔진 소스 `moby/daemon/stats.go`에서 확인했다. 도커 구역이 화면에 보일 때만 실행 중인 컨테이너를 2초쯤마다 `one_shot`으로 읽고, 숨기면 멈추는 방법을 권한다. 실제 비용은 재지 않았다.

### 계산

- **CPU:** `컨테이너 CPU 증가량 / 시스템 CPU 증가량`이 도커에 배정된 CPU 전체에서 차지하는 비율이다. `docker stats`는 여기에 CPU 수를 곱하므로 100%를 넘을 수 있다. 작업 관리자의 기준과 다르다는 점을 화면에 밝힌다.
- **메모리 [코드]:** 사용량에서 `inactive_file`을 뺀다. 되돌릴 수 있는 파일 캐시를 제외하는 계산이다(`tmop/src/docker/backend.rs`).
- **[문서]** WSL 2 안의 프로세스는 Windows API로 하나씩 볼 수 없다(`Argus/docs/not-planned.md`). 컨테이너의 메모리 합계는 WSL 가상 머신이 차지하는 메모리와도 다르다.
- **[코드]** 컨테이너의 Compose 프로젝트와 작업 폴더는 `com.docker.compose.project`와 `com.docker.compose.project.working_dir` 라벨에 있다. Node 서버와 같은 worktree로 묶는 데 쓸 수 있다.

### Docker Desktop이 꺼져 있을 때

- **[코드]** 파이프가 없으면 연결이 바로 실패한다. 오류 창 대신 「도커 꺼짐」으로 표시하고 10~30초마다 다시 확인한다. Moonlet이 Docker Desktop을 켜지는 않는다.
- **[코드]** 파이프가 바쁘면 `hyper-named-pipe`는 50ms마다 **끝없이** 다시 시도한다. `bollard`의 기본 시간 제한도 2분이다. 요청을 2~5초의 자체 시간 제한으로 감싸야 한다.
- 도커 작업은 다른 수집과 스레드를 나눈다. 도커가 멈춰도 CPU와 메모리 숫자는 계속 바뀌어야 한다.
- **[문서]** Docker Desktop의 Resource Saver는 컨테이너가 없을 때 엔진을 잠시 멈춘다. **[추측]** 자주 조회하면 이 기능을 방해할 수 있으므로 시험이 필요하다.

## 5. egui 창과 트레이

| 기능 | 결과 | 근거와 주의점 |
|---|---|---|
| 투명, 테두리 없음, 항상 위 | 된다 | Rigvane이 egui 0.38로 쓴다. 보정이 필요하다. |
| 투명도 조절 | 된다 | 배경색의 투명도를 바꾼다. `App::clear_color`도 투명으로 바꿔야 한다. |
| 클릭 통과 | 된다 | `ViewportCommand::MousePassthrough`를 쓴다. 켜면 egui가 마우스 입력을 받지 못한다. |
| 작은 창과 큰 창 전환 | 된다 | `ViewportCommand::InnerSize`를 쓴다. 투명 여부는 바꿀 수 없다. |
| 트레이 | 된다 | `tray-icon`을 화면 스레드에서 만든다. |
| 뒤 흐림 | **미확인** | egui 자체 기능은 없다. |

표의 「된다」는 실제 프로젝트의 코드로 확인했다는 뜻이다. 우리가 실행해 본 것은 아니다.

### 알려진 문제

- **[문서]** [egui #4451](https://github.com/emilk/egui/issues/4451): 일부 환경에서 투명 창이 불투명하게 나온다. 최근 보고에서는 같은 PC에서 `glow`는 정상이었고 `wgpu`의 Vulkan, DX12, OpenGL은 모두 문제가 있었다.
- **[문서]** [egui #8750](https://github.com/emilk/egui/issues/8750): 0.35부터 Windows에서 그림자를 끌 수 없어, 투명하고 테두리 없는 창에 밝은 틀이 비친다.
- **[문서]** [egui #2537](https://github.com/emilk/egui/issues/2537): 창을 만들 때 클릭 통과를 켜면 창이 보이지 않을 수 있다. 창이 보인 뒤에 켠다.
- **[문서]** [egui #4886](https://github.com/emilk/egui/issues/4886): 클릭 통과 중에는 egui가 마우스와 키보드를 처리하지 못한다. 전역 단축키와 트레이 메뉴 양쪽에 끄는 방법을 둔다.
- **[코드]** 전체 화면 전용 모드의 게임 위에는 뜨지 않는다(Rigvane의 설명).

### 가져올 만한 창 보정

`rigvane/app/src/platform.rs`와 `start.rs`에 다음 처리가 있다. **[코드]**

- 창 메시지를 가로채 테두리와 그림자를 없앤다.
- NVIDIA 드라이버에서 배경이 검게 나오는 문제를 피한다.
- Alt+Tab 목록에서 위젯을 숨긴다.
- OpenGL로 시작하지 못하면 DX12로 다시 시도한다.

창 위치는 물리 픽셀로 저장하고, 모니터가 빠졌으면 보이는 곳으로 옮긴다(`thermal-eye/src/window.rs`). 화면 오른쪽에 둔 위젯은 크기가 바뀔 때 오른쪽 가장자리를 고정하는 편이 자연스럽다. Argus가 이렇게 한다.

### 트레이와 단축키

- **[코드]** 이벤트가 오면 채널로 보내고 `request_repaint()`로 화면을 깨운다(`tmop/src/tray/win.rs`). 주기적으로 확인할 필요가 없다.
- **[코드]** 다른 앱이 이미 쓰는 단축키는 등록에 실패한다. 실패를 알리고 다른 키를 고르게 한다. 실패한 상태에서는 클릭 통과를 켜지 않는 편이 안전하다.
- **[코드]** `computer-dashboard/src/main.rs`의 주석은 eframe이 끝나면서 트레이 아이콘을 없앨 때 프로그램이 멈춘 적이 있다고 적었다. 트레이를 먼저 없애고 끝내는 순서를 시험해야 한다.

### 뒤 흐림

- **[코드]** `window-vibrancy`에는 아크릴과 미카를 켜는 함수가 있다. neohtop은 Tauri 창에서 쓴다.
- **[코드]** Windows 11의 새 아크릴 방식에서는 색과 투명도를 직접 정할 수 없다. 예전 방식은 비공식 API이고, 끌거나 크기를 바꿀 때 느려질 수 있다고 안내한다.
- **[추측]** egui의 투명 창과 테두리 제거 처리를 함께 쓸 때 모서리나 배경이 깨질 수 있다. 작은 시험 프로그램으로 먼저 확인한다.

## 6. 오래 켜 두기

### 숫자가 멈추지 않게

- 수집은 화면과 다른 스레드에서 하고, 가장 최근 결과만 화면에 넘긴다. 화면이 숨어도 수집은 계속된다.
- 멈출 수 있는 작업(PDH, 도커, 디스크)은 스레드와 시간 제한을 나눈다.
- 마지막으로 성공한 시각을 저장한다. 10초 넘게 새 값이 없으면 숫자를 흐리게 하고 「멈춤」이라고 표시한다. 오래된 값을 현재 값처럼 보여 주지 않는다.
- 간격을 1초로 가정하지 않고 실제 경과 시간으로 나눈다. 절전에서 깨어나면 첫 표본을 버리고 다시 시작한다. **[코드]** Argus는 35초가 넘는 간격을 버린다.
- PDH가 실패하면 쿼리를 새로 연다. **[코드]** `sysinfo/src/windows/system.rs`도 이렇게 한다.

### 메모리가 새지 않게

- 그래프 기록은 길이가 정해진 버퍼에 둔다.
- 끝난 프로세스와 컨테이너의 정보는 매번 정리한다.
- 핸들은 `Drop`으로 닫고 필요 이상 오래 쥐지 않는다.
- PDH 쿼리와 카운터는 매초 만들지 않고 계속 쓴다.
- 버퍼가 갑자기 커졌다면 나중에 줄인다.

### 화면 비용

**[코드]** eframe 0.38은 창이 숨어 있어도 다시 그리기를 요청하면 `App::logic`을 부르고, `ui`는 부르지 않는다(`egui/crates/eframe/src/epi.rs`). 새 표본이나 입력이 있을 때만 다시 그린다. 계속 움직이는 효과는 넣지 않는다.

### 확인 방법

- Moonlet이 쓰는 CPU, 비공개 메모리, 핸들 수, GDI 객체 수를 스스로 기록한다. `tmop/src/metrics/cost.rs`와 Argus의 자체 메모리 기록이 좋은 예다.
- 24시간 이상 켜 두고 이 값들이 계속 늘지 않는지 본다.
- 절전, 화면 잠금, 모니터 분리, 탐색기 재시작, 도커 켜고 끄기를 시험한다.

## 라이선스

- **AGPL·GPL 코드를 옮기면** Moonlet을 배포할 때 전체를 그 라이선스의 조건으로 공개해야 한다. 다른 언어로 바꾸거나 조금 고쳐 쓰는 것도 같다. AGPL은 네트워크로 서비스할 때의 조건이 더 있다. 저장소가 공개되어 있어도 MIT 같은 라이선스를 고를 수 없게 되므로 Argus와 TMOP은 **생각만 참고**한다.
- 이 두 프로젝트를 읽고 알게 된 Windows API는 Microsoft 문서와 System Informer의 MIT 헤더를 근거로 직접 구현한다.
- **MIT 코드를 옮기면** 원래 저작권 문구와 라이선스 전문을 함께 둔다.
- **Apache-2.0 라이브러리는** 라이선스 전문과, 있으면 `NOTICE`를 배포물에 넣는다.
- Moonlet의 라이선스는 아직 정하지 않았다. 추천 조합에는 MIT나 Apache-2.0을 고르는 데 걸리는 것이 없다.

이 내용은 법률 자문이 아니다.

## 프로젝트별 정리

각 저장소의 LICENSE 파일을 확인했다.

| 프로젝트 | 라이선스 | 구분 | 볼 것 | 읽은 커밋 |
|---|---|---|---|---|
| [Rigvane](https://github.com/PericlesBogris/rigvane) | MIT | 코드 일부 가져오기 | egui 0.38 투명 위젯, 창 보정, PDH GPU | `68d292a` |
| [System Informer](https://github.com/winsiderss/systeminformer) | MIT | 코드 일부 가져오기 | Windows 내부 구조체와 정확한 계산. C로 작성됨 | `165802f` |
| [bottom](https://github.com/ClementTsang/bottom) | MIT | 코드 일부 가져오기 | `sysinfo` 사용법. 터미널 앱 | `2dcc8f0` |
| [Pane](https://github.com/TxsharDev/Pane) | MIT | 코드 일부 가져오기 | 프로세스별 GPU | `2fa4f25` |
| [Thermal Eye](https://github.com/H3katonkheir/thermal-eye) | MIT | 코드 일부 가져오기 | 창 위치 저장, 중복 실행 방지 | `8bc299f` |
| [chronodesk](https://github.com/superhelten/chronodesk) | MIT | 코드 일부 가져오기 | 항상 위와 클릭 통과를 묶은 잠금 기능 | `2d9d962` |
| [computer-dashboard](https://github.com/leevny/computer-dashboard) | MIT | 생각만 참고 | 작은 계기판 모양. 일부만 읽음 | `3f4de3a` |
| [NeoHtop](https://github.com/Abdenasser/neohtop) | MIT | 생각만 참고 | 화면 구성과 포트 조회. Tauri 앱이라 구조가 다름 | `dab34f5` |
| [egui_overlay](https://github.com/coderedart/egui_overlay) | MIT | 쓰지 않음 | egui 0.29에 머물러 있고 2025년 1월 이후 갱신이 없음 | `9cae8ff` |
| [Argus](https://github.com/Ray-lea/Argus) | AGPL-3.0 이상 | 생각만 참고 | 정확한 수집, 위젯 동작, 장기 실행 기록. GPUI로 만듦 | `96e4fb6` |
| [TMOP](https://github.com/tekikaito/tmop) | GPL-3.0 | 생각만 참고 | egui, 도커, 트레이를 함께 쓴 작업 관리자 | `05401be` |
| [sysinfo](https://github.com/GuillaumeGomez/sysinfo) | MIT | 라이브러리로 쓰기 | 명령줄, 작업 폴더, 전체 값 | `a33a0fd` |
| [listeners](https://github.com/GyulyVGC/listeners) | MIT | 라이브러리로 쓰기 | PID별 열린 포트. 소스는 읽지 않음 | 해당 없음 |
| [bollard](https://github.com/fussybeaver/bollard) | Apache-2.0 | 라이브러리로 쓰기 | Docker API | `18aaad0` |
| [hyper-named-pipe](https://github.com/fussybeaver/hyper-named-pipe) | Apache-2.0 | `bollard`가 함께 사용 | 파이프가 바쁠 때의 재시도 | `97b8020` |
| [egui](https://github.com/emilk/egui) | MIT 또는 Apache-2.0 | 라이브러리로 쓰기 | 화면과 창 | `74e4dac` |
| [winit](https://github.com/rust-windowing/winit) | Apache-2.0 | `eframe`이 함께 사용 | 투명과 클릭 통과 구현. 0.30.13 기준으로 확인 | `3673101` |
| [tray-icon](https://github.com/tauri-apps/tray-icon) | MIT 또는 Apache-2.0 | 라이브러리로 쓰기 | 트레이 | `f431271` |
| [global-hotkey](https://github.com/tauri-apps/global-hotkey) | MIT 또는 Apache-2.0 | 라이브러리로 쓰기 | 전역 단축키 | `07e56d4` |
| [window-vibrancy](https://github.com/tauri-apps/window-vibrancy) | MIT 또는 Apache-2.0 | 시험 뒤 결정 | 창 뒤 흐림 | `1f1183e` |

## 만들기 전에 시험할 것

1. 투명하고 테두리 없는 egui 창이 이 앱을 쓸 PC에서 제대로 보이는지, 세 크기로 깜박임 없이 바뀌는지 확인한다.
2. 클릭 통과를 켜고, 단축키와 트레이로 다시 끌 수 있는지 확인한다.
3. 같은 창에 `window-vibrancy`를 켜 본다. 문제가 있으면 흐림을 뺀다.
4. CPU와 메모리를 1초마다 읽어 작업 관리자와 비교하고, 수집에 드는 CPU를 잰다.
5. 도커 조회 비용과 Resource Saver에 주는 영향을 잰다.
