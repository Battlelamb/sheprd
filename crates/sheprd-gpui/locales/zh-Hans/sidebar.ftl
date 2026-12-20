sidebar-header-spaces = 工作区
sidebar-header-devices = 设备
sidebar-header-agents = 智能体
sidebar-label = 侧边栏
sidebar-workspaces-label = 工作区
sidebar-devices-label = 设备
sidebar-agents-label = 智能体
sidebar-collapse-all-hosts = 折叠所有主机
sidebar-expand-all-hosts = 展开所有主机
sidebar-no-agents = 暂无智能体
sidebar-no-matching-agents = 没有匹配的智能体

sidebar-new = 新建
sidebar-new-workspace = 新建工作区
sidebar-menu = 菜单
sidebar-menu-label = 菜单

sidebar-sort-grouped = 按工作区分组
sidebar-sort-priority = 按优先级排序
sidebar-agents-sort = 智能体排序：{ $sort }
sidebar-agents-view = 智能体：{ $view }

sidebar-status-working = 工作中
sidebar-status-blocked = 等待处理
sidebar-status-done = 已完成
sidebar-status-idle = 空闲
sidebar-status-unknown = 未知

sidebar-spoken-separator = { "，" }
sidebar-spoken-linked-worktree = 关联工作树
sidebar-spoken-connected = 已连接
sidebar-spoken-disconnected = 已断开
sidebar-spoken-working = { $count } 个正在工作

sidebar-rail-in = { $place }中的{ $name }
sidebar-rail-status = { $text }（{ $status }）
sidebar-rail-host = { $host }：{ $text }
sidebar-rail-collapsed = { $host }（已折叠）

sidebar-origin-local = 本机
sidebar-origin-ssh = SSH 主机
sidebar-origin-lan = 通过 SSH 连接的本地网络主机
sidebar-origin-route = 路由：{ $route }
sidebar-origin-tailscale = 通过 SSH 连接的 Tailscale 主机
sidebar-origin-wsl = WSL 发行版
sidebar-origin-cloud = { $provider } { $noun ->
        [VM] 虚拟机
        [container] 容器
        [sandbox] 沙盒
        [sprite] Sprite
        [workspace] 工作区
       *[machine] 云主机
    }
sidebar-origin-cloud-ssh = 通过 SSH 连接的{ $provider } { $noun ->
        [VM] 虚拟机
        [container] 容器
        [sandbox] 沙盒
        [sprite] Sprite
        [workspace] 工作区
       *[machine] 云主机
    }
sidebar-workspace-move-not-sent = 未能发送工作区移动请求：{ $error }

sidebar-primary = 主工作树
sidebar-spoken-muted = 通知已静音
sidebar-pull-request-unopened = +PR

sidebar-group-all = 所有分组
sidebar-agents-group = 智能体分组：{ $group }
sidebar-coordinator-row = 协调器：{ $row }
sidebar-merge-hosts-by-host = 按主机
sidebar-view-section = 侧边栏视图
sidebar-view-workspaces-desc = 所有主机、仓库与工作树
sidebar-view-project-groups = 项目分组
sidebar-view-project-groups-desc = 自定义文件夹与多仓库智能体
sidebar-view-switch-tooltip = 切换侧边栏视图或主机分组方式
sidebar-host-grouping-section = 主机分组
sidebar-host-grouping-by-host-desc = 按每台设备分组显示
sidebar-host-grouping-merged = 按项目合并
sidebar-host-grouping-merged-desc = 跨主机合并同一仓库
sidebar-host-grouping-hide-host = 隐藏主机标题
sidebar-host-grouping-hide-host-desc = 直接在仓库下平铺工作树
sidebar-project-group-new = 新建项目分组
sidebar-project-group-placeholder = 分组名称
sidebar-project-group-remove = 移除分组
sidebar-project-group-cancel = 取消
sidebar-project-group-ungrouped = 未分组
sidebar-project-group-empty = 还没有项目分组，点击 + 将仓库归为一组。
