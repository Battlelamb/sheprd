settings-fleet-section = 플릿
settings-fleet-lead = 모든 컴퓨터와 휴대폰을 하나로 묶어서, 한 기기에 추가한 호스트를 다른 모든 기기에서 쓸 수 있게 합니다. 원격 제어는 휴대폰 하나를 이 컴퓨터와 페어링하고, 플릿은 내 모든 기기를 연결합니다. 플릿을 쓰려면 원격 제어를 켜야 합니다.
settings-fleet-needs-remote = 플릿에는 원격 제어가 필요합니다
settings-fleet-needs-remote-off = 원격 제어가 꺼져 있습니다. 이 컴퓨터의 원격 제어 서비스가 플릿을 보관하고 서명하므로, 플릿을 만들거나 참여하려면 켜세요.
settings-fleet-needs-remote-down = 원격 제어는 켜져 있지만 서비스가 답하지 않습니다: { $error }
settings-fleet-needs-remote-open = 원격 제어 열기
settings-fleet-needs-remote-restart = 다시 시작
settings-fleet-none = 플릿에 없음
settings-fleet-none-description = 컴퓨터와 휴대폰이 호스트를 함께 쓰도록 플릿을 만드세요. 이 Sheprd가 SSH로 연결하는 컴퓨터는 이 페이지에서 플릿에 참여합니다.
settings-fleet-none-failed = 플릿을 읽지 못했습니다: { $error }
settings-fleet-reading = 플릿을 읽는 중…
settings-fleet-create = 플릿 만들기
settings-fleet-failed = 플릿이 그 작업을 하지 않았습니다
settings-fleet-members = 구성원
settings-fleet-hosts = 호스트
settings-fleet-machines = 연결된 머신
settings-fleet-kind-computer = 컴퓨터
settings-fleet-kind-phone = 휴대폰
settings-fleet-admitted-by = { $member }이(가) 승인함
settings-fleet-founder = 플릿을 만듦
settings-fleet-this-computer = 이 컴퓨터
settings-fleet-remove = 제거
settings-fleet-leave = 나가기
settings-fleet-cancel = 취소
settings-fleet-remove-why = 이유가 무엇인가요? 보안이 뚫린 기기는 그 기기가 추가한 것도 모두 함께 제거합니다.
settings-fleet-reason-lost = 잃어버림
settings-fleet-reason-compromised = 보안이 뚫림
settings-fleet-reason-retired = 더 이상 쓰지 않음
settings-fleet-remove-only = 모든 곳에서 제거했습니다. 이 기기가 추가한 것은 남습니다.
settings-fleet-remove-with = 모든 곳에서 제거했습니다. 이 기기가 추가한 구성원 { $members }명과 호스트 { $hosts }대도 함께 제거했습니다.
settings-fleet-host-line = { $member }이(가) 추가함 · { $allowed ->
    [0] 허용된 컴퓨터 없음
   *[other] 컴퓨터 { $allowed }대 허용
}
settings-fleet-host-held = 두 구성원이 서로 다른 키로 추가했습니다. 키를 확인할 수 있는 컴퓨터에서 여세요.
settings-fleet-host-member = { $member } 허용
settings-fleet-host-access = 접근 권한
settings-fleet-host-access-hide = 접근 권한 숨기기
settings-fleet-host-version = Sheprd { $version }
settings-fleet-host-up-to-date = 최신
settings-fleet-host-update-available = 업데이트 있음
settings-fleet-host-update-to = 업데이트 있음({ $latest })
settings-fleet-host-updating = 업데이트하는 중…
settings-fleet-host-update-failed = 업데이트 실패
settings-fleet-remove-host = 모든 곳에서 제거
settings-fleet-remove-host-ask = 모든 컴퓨터가 이 호스트에 접근할 수 없게 됩니다.
settings-fleet-suspended = { $member }이(가) 차단되었습니다
settings-fleet-suspended-description = 이 기기의 기록보다 제거 소식이 먼저 도착했습니다. 기록이 정리될 때까지 차단된 상태로 남습니다.
settings-fleet-equivocating = { $member }이(가) 두 곳에서 서명했습니다
settings-fleet-equivocating-description = 이 키가 두 기기에서 쓰이고 있습니다. 디스크 복제, 백업 복원, 도난일 수 있습니다. 제거할 때까지 이 기기가 추가하는 것은 효력이 없습니다.
settings-fleet-machines-none = 연결한 다른 컴퓨터가 없습니다
settings-fleet-machines-none-description = 이 창에서 SSH로 연결한 기기가 표시됩니다. 기기를 플릿에 초대하거나 호스트로 공유할 수 있습니다.
settings-fleet-machine-member = 플릿에 있음
settings-fleet-machine-outside = 플릿에 없음
settings-fleet-machine-failed = 물어보지 못함
settings-fleet-machine-removed = 플릿에서 제거됨
settings-fleet-machine-unknown = 확인하는 중…
settings-fleet-machine-working = 작업하는 중…
settings-fleet-restart-daemon = 다시 시작
settings-fleet-restart-daemon-label = { $machine }의 데몬 다시 시작
settings-fleet-restart-all = 모든 데몬 다시 시작
settings-fleet-restart-all-description = 이 목록에서 연결할 수 있는 모든 컴퓨터의 원격 제어 데몬이나 릴레이 에이전트를 다시 시작합니다. 터미널과 에이전트는 계속 실행됩니다.
settings-fleet-restart-all-button = 모두 다시 시작
settings-fleet-invite = 초대
settings-fleet-invite-ask = 이 컴퓨터를 초대할까요? 그 컴퓨터가 내 호스트에서 터미널을 열고, 내 컴퓨터들도 그 컴퓨터에서 터미널을 엽니다.
settings-fleet-share = 공유
settings-fleet-share-ask = 아래에서 허용한 컴퓨터와 이 호스트를 공유합니다:
settings-fleet-machine-agent = 플릿의 일반 호스트
settings-fleet-machine-no-daemon = 여기에는 Sheprd가 없습니다. 일반 호스트로 공유할 수 있습니다
settings-fleet-machine-unchecked = SSH 키를 확인하지 않아서 플릿이 공유할 수 없습니다
settings-fleet-share-plain = 일반 호스트로 공유
settings-fleet-share-plain-ask = 이 컴퓨터에 sheprd-relay-agent를 설치하고, 이 컴퓨터의 릴레이에서 사용자 서비스로 실행하며, 아래에서 허용한 컴퓨터가 SSH로 들어오게 합니다:
settings-fleet-removed = 이 컴퓨터는 더 이상 플릿에 없습니다
settings-fleet-hosted = 이 컴퓨터는 플릿의 공유 호스트입니다
settings-fleet-hosted-description = 플릿은 여기서 허용한 컴퓨터가 이 컴퓨터에서 터미널을 열게 합니다. 구성원이 아니므로 아무것도 서명하지 않으며, 플릿에서 제거하는 것은 구성원이 합니다.
settings-fleet-removed-description = 구성원 한 명이 이 컴퓨터를 제거했습니다. 이 컴퓨터의 키는 더 이상 어디서도 효력이 없습니다. 여기서 플릿을 잊어 남긴 것을 지운 뒤, 새로 승인받아 다시 참여하세요.
settings-fleet-forget = 플릿 잊기
settings-fleet-scrub = 플릿 접근 제거
settings-fleet-scrub-ask = 플릿이 이 계정에 접근하는 모든 길을 지웁니다. authorized_keys 줄과 릴레이 에이전트 항목이 해당합니다. 아무것도 서명하지 않고 접근만 거둡니다.
settings-fleet-scrub-description = 어떤 구성원도 연결할 수 없는 컴퓨터를 위한 마지막 수단입니다. 어떤 플릿이든 이 컴퓨터에 쓴 것을 지웁니다.
settings-fleet-unsaved = 플릿 호스트 { $count }곳을 기기에 추가하지 못했습니다
settings-fleet-joins = 참여 대기 중
settings-fleet-join-line = 휴대폰 · { $device }을(를) 거쳐 요청함
settings-fleet-join-ask = 이 휴대폰을 승인할까요? 플릿의 모든 Sheprd 호스트에 연결하고, 플릿에 참여하는 컴퓨터를 승인할 수 있습니다.
settings-fleet-admit = 승인
settings-fleet-update-card-title = { $count ->
    [1] 플릿에 Sheprd 업데이트가 있습니다
   *[other] 플릿 컴퓨터 { $count }대에 Sheprd 업데이트가 있습니다
}
settings-fleet-update-card-description = { $machines }. 각 컴퓨터가 서명된 릴리스를 내려받아 설치하고 다시 시작합니다(이 컴퓨터는 마지막). 터미널과 에이전트는 계속 실행됩니다.
settings-fleet-update-running-title = 플릿 컴퓨터 { $count }대의 Sheprd를 업데이트하는 중
settings-fleet-update-running-description = 각 컴퓨터가 릴리스를 내려받아 설치한 뒤 다시 시작합니다. 터미널과 에이전트는 계속 실행됩니다.
settings-fleet-update-failed-title = 플릿 Sheprd 업데이트 { $count }건이 끝나지 않았습니다
settings-fleet-update-working = 업데이트하는 중…
settings-fleet-update-confirm = { $count ->
    [1] 컴퓨터 1대 업데이트
   *[other] { $count }대 모두 업데이트
}
settings-fleet-update-row-title = 플릿 전체의 Sheprd 업데이트
settings-fleet-update-row-description = 연결할 수 있는 플릿 컴퓨터 { $count }대를 한 번에 확인하고 업데이트합니다.
settings-fleet-update-row-ask = { $machines }을(를) 확인하고 업데이트할까요? 각 컴퓨터가 서명된 릴리스를 내려받아 설치하고 다시 시작합니다(이 컴퓨터는 마지막). 터미널과 에이전트는 계속 실행됩니다.
settings-fleet-update-row-none = 지금 업데이트할 수 있는 플릿 컴퓨터가 없습니다.
settings-fleet-update-button = 모두 업데이트…
settings-fleet-machine-elsewhere = 다른 플릿에 속함
settings-fleet-join-card = { $machine }에 이미 플릿이 있습니다
settings-fleet-join-card-description = 구성원 { $members }명 · { $hosts ->
    [0] 호스트 없음
   *[other] 호스트 { $hosts }대
}. 참여하면 그 구성원들이 이 컴퓨터에 연결하고, 이 컴퓨터도 그들에게 연결합니다. 이 Sheprd가 SSH로 { $machine }에 연결하므로 { $machine }이(가) 바로 승인합니다.
settings-fleet-join-card-join = { $machine }의 플릿에 참여
settings-fleet-join-card-through = { $machine } 경유
settings-fleet-join-card-create = 내 플릿 만들기
settings-fleet-invite-card = 연결 가능한 컴퓨터 { $count }대가 이 플릿에 속하지 않습니다
settings-fleet-invite-card-description = { $machines } · { $count }대를 초대하면 플릿 구성원이 해당 컴퓨터에서 터미널을 열 수 있고, 초대한 컴퓨터에서도 구성원의 터미널을 열 수 있습니다.
settings-fleet-invite-card-invite = { $count }대 초대
settings-fleet-invite-card-later = 나중에
settings-fleet-share-plain-card = 연결할 수 있는 일반 SSH 호스트 { $count }대가 플릿에 없습니다
settings-fleet-share-plain-card-description = { $machines }. 공유하면 해당 호스트에 sheprd-relay-agent를 사용자 서비스로 설치해, 플릿이 이 컴퓨터의 릴레이를 거쳐 SSH로 연결할 수 있게 합니다.
settings-fleet-share-plain-card-share = { $count ->
    [1] 공유
   *[other] { $count }대 모두 공유
}
settings-fleet-stuck-title = { $count ->
    [1] 컴퓨터 1대가 플릿 동기화를 멈췄습니다
   *[other] 컴퓨터 { $count }대가 플릿 동기화를 멈췄습니다
}
settings-fleet-stuck-full-here = 이 컴퓨터의 플릿 로그가 가득 찼습니다.
settings-fleet-stuck-full = { $machine }의 플릿 로그가 가득 찼습니다.
settings-fleet-stuck-behind = { $machine }이(가) { $duration } 동안 플릿 변경 사항을 받지 않았습니다.
settings-fleet-stuck-split-here = 플릿이 나뉘었습니다. 이 컴퓨터와 다른 컴퓨터가 플릿 로그를 따로 정리하여 서로의 변경 사항을 거부합니다.
settings-fleet-stuck-split-description = 다른 쪽 컴퓨터가 이 컴퓨터의 연결을 거부할 수 있으며, 그쪽에서 변경한 접근 권한이나 제거가 이 컴퓨터에 전달되지 않습니다. 각 컴퓨터에서 “sheprd fleet status”를 실행하여 어떤 로그가 다른지 확인하세요.
settings-fleet-stuck-waiting-here = 도착하지 않은 이전 변경 사항을 기다리는 플릿 변경 사항이 이 컴퓨터에 { $count }개 있습니다.
settings-fleet-stuck-description = 따라잡을 때까지 새 컴퓨터를 알지 못하고 그 연결을 거부합니다. 데몬을 다시 시작하면 현재 빌드를 불러와 가득 찬 로그를 정리하며, 터미널과 에이전트는 계속 실행됩니다.
settings-fleet-stuck-restart = { $count ->
    [1] 다시 시작
    [2] 둘 다 다시 시작
   *[other] { $count }대 모두 다시 시작
}
settings-fleet-stuck-minutes = { $count } 분
settings-fleet-stuck-hours = { $count } 시간
settings-fleet-stuck-days = { $count } 일
