pub(super) fn render_script_core(
    token_js: &str,
    smoke_js: &str,
    verify_buttons_js: &str,
    lang_js: &str,
    theme_js: &str,
    icon_eye_js: &str,
    icon_eye_off_js: &str,
    icon_monitor_js: &str,
) -> String {
    format!(
        r#"  (function () {{
    const TOKEN = {token_js};
    const SMOKE = {smoke_js};
    const VERIFY_ALL_BUTTONS = {verify_buttons_js};
    const ICON_EYE_SVG = {icon_eye_js};
    const ICON_EYE_OFF_SVG = {icon_eye_off_js};
    const ICON_MONITOR_SVG = {icon_monitor_js};
    let CURRENT_LANG = {lang_js};
    let CURRENT_THEME = {theme_js};
    let CURRENT_SETTINGS_ROLE = 'remote';
    let HOME_TEMP_PW_RAW = '';
    let HOME_TEMP_PW_REVEALED = false;
    let HOME_INVITE_URL_RAW = '';
    let HOSTS = [];
    let SELECTED_HOST = null;
    let ACTIVE_SESSIONS = [];
    let CUSTOM_SHORTCUTS = [];
    let CUSTOM_SHORTCUTS_REQ_SEQ = 0;
    let CUSTOM_SHORTCUTS_LAST_ERR = '';
    let REMOTE_BROWSE_PATH = '';
    let REMOTE_PARENT_PATH = null;
    let PENDING_AUTH_UUID = null;
    let AUTH_WRONG_PW_ATTEMPTS = 0;
    let AUTH_FLOW_GEN = 0;
    let AUTH_WAIT_ABORT = null;
    const MAX_AUTH_PW_ATTEMPTS = 3;
    let CTRL_SESSION_MUTATION_GEN = 0;
    const CTRL_BITRATE_CONFIRMED = new Map();

    const I18N = {{
      'zh-CN': {{
        syncClipboard: '串流时同步文本剪贴板',
        syncClipboardHint: '从下次连接起，仅在单个活动会话中双向同步新复制的文字，可能包含敏感信息。',
        hostVddHint: "基于 Linux 内核 DRM VKMS 挂载真实虚拟显示器，无物理屏或需要独立超级屏时一键启用。",
        hostVddTitle: "显示与虚拟屏幕（超级屏）",
        prefCaptureSystemKeys: "全屏串流时接管系统快捷键",
        prefCaptureSystemKeysHint: "将 Alt+Tab、Super 等系统组合键直接发送给远端主机",
        prefCursorScale: "鼠标指针大小",
        prefCursorScaleHint: "调整串流窗口内本地鼠标指针缩放比例（1%–200%，默认 100%）",
        prefLockOnDisconnect: "断开串流后自动锁定远端主机",
        prefLockOnDisconnectHint: "结束远程桌面会话时自动触发主机锁屏",
        prefPrivacyScreen: "隐私屏（熄灭远端实体显示器）",
        prefPrivacyScreenHint: "串流期间要求远端主机仅保留虚拟屏并熄灭实体屏幕防窥",
        prefSmartSuperScreen: "自动匹配超级屏（虚拟显示器）",
        prefSmartSuperScreenHint: "连接支持虚拟屏的主机时，自动切至超级屏匹配本机分辨率与比例",
        superScreenMetaHint: "对齐 V6.6 桌面端策略：自动匹配远端虚拟屏、隐私防窥屏、断开锁屏与系统快捷键接管。",
        superScreenMetaTitle: "超级屏与会话操控",
        placeholder_remoteTarget: "对方的 9 位远控码，如 123 456 789（也可粘贴邀请链接 / IP）",
        placeholder_remotePassword: "对方的临时密码或固定密码（已信任的设备可不填）",
        placeholder_shortcutName: "自定义名称 (如 复制)",
        placeholder_temporaryPassword: "4-32 位临时密码",
        placeholder_generatedInvitation: "设置访问密码后自动生成邀请链接",
        placeholder_accessPassword: "输入访问密码",
        placeholder_sshName: "名称 (如 Workstation)",
        placeholder_address: "主机 IP / 域名",
        placeholder_username: "用户名",
        placeholder_port: "端口",
        placeholder_command: "输入远程命令...",
        placeholder_hostName: "主机名称 (如 My-Desktop)",
        placeholder_addTarget: "9 位远控码、邀请链接或局域网 IP (如 192.168.1.50)",
        placeholder_httpPort: "HTTP 端口 (默认 48989)",
        placeholder_macAddress: "MAC 地址 (可选，用于 WoL)",
        placeholder_nickname: "设备备注名 (可选)",
        placeholder_inviteTarget: "9 位远控码、邀请链接或局域网 IP",
        placeholder_connectionPassword: "输入连接密码",
        rotateOnce: "用一次切换",
        rotate5: "5 分钟切换",
        rotate10: "10 分钟切换",
        rotateSpecified: "指定时间切换",
        rotateNever: "不切换",
        customOption: "自定义",
        resMatch: "跟随主控端（填满屏幕）",
        onboardButton: "新手引导",
        vddDriver: "Linux 虚拟屏驱动 (VKMS)",
        vddCreate: "创建虚拟屏",
        vddRemove: "移除虚拟屏",
        vddInstall: "复制 VKMS 安装命令",
        vddInventory: "当前可用显示器",
        audioSetup: "虚拟音频与外设驱动引导",
        audioInstall: "复制安装命令",
        audioSpeakerInstall: "复制虚拟扬声器命令",
        inputPermission: "复制授权命令",
        saveSimple: "保存",
        rotationChoice: "切换策略",
        rotationHelp: "控制临时密码自动轮换时机（默认用一次后切换）",
        hostSaving: "正在保存主机…",
        parsingInvitation: "正在解析邀请链接…",
        approvalWait: "正在等待主机确认，也可以直接输入连接密码完成授权（连续错误 3 次将中止连接）。",
        rememberPasswordLocal: "记住密码（本地保存，下次连接自动验证）",
        historyTitle: "连接历史 · 9 位远控码记录",
        clearCodes: "清空历史",
        closeModal: "关闭",
        guideHeading: "PiuLink Host · 首次使用引导",
        skipGuide: "跳过引导",
        guidePrevious: "← 上一步",
        guideNext: "下一步 →",
        suiteSubtitle: 'Linux 整合端',
        navDevices: '我的设备',
        navLocalHost: '本机被控端',
        navSsh: 'SSH 终端',
        navFiles: '文件传输',
        navSettings: '设置',
        navDiag: '诊断与更新',
        navDiagShort: '设备自查',
        roleRemote: '控制远端',
        roleHost: '本机被控',
        roleGeneral: '通用与诊断',
        subStreamNet: '画面与网络',
        subHostService: '被控服务与授权',
        settingsStreamMetaTitle: '画面、帧率与音频',
        prefResolution: '分辨率 (宽 × 高)',
        prefResolutionHint: '连接远端主机时的默认视频流分辨率',
        prefFps: '帧率上限 (FPS)',
        prefFpsHint: '目标串流刷新率',
        prefBitrate: '目标码率 (kbps)',
        prefBitrateHint: '更高码率提供更清晰画面，建议局域网 20000+ kbps',
        prefCodec: '视频编码格式',
        prefCodecHint: '优先使用硬件编解码支持的格式',
        prefAudio: '音频声道',
        prefAudioHint: '远端声音回传声道布局',
        prefPacing: '帧同步策略 (Pacing)',
        prefPacingHint: '在最低延迟与画面平滑度之间平衡',
        prefHdrHint: '在支持的显示器与编码器上启用 HDR 10-bit 串流',
        hostSessionMode: '采集会话模式',
        hostSessionModeHint: '按当前桌面环境切换 Desktop / Niri / Headless 模式',
        hostInviteMetaHint: '开启后可生成跨网直连邀请链接，随时支持轮换或关闭。',
        sshExecTitle: '远程命令执行',
        sshExecHint: '选择已保存的 SSH 主机并运行命令查看实时输出。',
        diagReportLabel: '本机运行环境自查结果',
        toggleTheme: '切换主题',
        remoteControlTitle: '远程控制',
        scanLanBtn: '扫描局域网',
        lanDiscoverTitle: '局域网在线设备扫描',
        connHistoryBtn: '连接历史',
        roleStepControl: '控制别人的电脑',
        roleStepHost: '让别人控制本机',
        heroCodePill: '九位远控码 · 临时/固定密码',
        heroConnectTitle: '连接到另一台电脑',
        heroConnectGuide: '在对方电脑的 PiuLink 首页找到「本机远控码」和「临时密码」，填入下方即可连接。',
        heroConnectBtn: '连接桌面 ↗',
        heroRememberPwd: '记住此设备连接密码（本地保存，下次自动验证）',
        devicesSectionTip: '点「连接」开始远控 · 可在卡片中管理应用、唤醒或移除',
        emptyHostsTitle: '还没有保存的设备',
        emptyHostsDesc: '可在上方输入对方 9 位远控码直连，或点击右侧按钮手动添加局域网主机。',
        hostStatusReady: '已就绪',
        homeHostHint: '把远控码和临时密码告诉对方，即可连接本机。',
        homeRemoteCodeLabel: '本机远控码',
        rotationPolicyLabel: '切换策略',
        fixedPwdLabel: '固定密码',
        editBtn: '修改',
        homeHostShareTip: '手机扫码或复制邀请链接也能跨网连接',
        copyInviteLink: '复制邀请链接',
        hostCenterLink: '本机被控中心',
        prefAdvancedTitle: '进阶画质选项（帧同步 / HDR / 鼠标指针）',
        prefAdvancedHint: '默认已按最佳兼容性配置 · 仅在有特殊需求时展开调整',
        prefsStickyNote: '修改后点击保存，下次连接时生效（运行中会话的码率会实时同步）',
        ctrlGroupCommon: '常用',
        ctrlGroupVideo: '画面与画质',
        ctrlGroupInput: '鼠标与键盘',
        ctrlGroupTools: '会话工具',
        ctrlGroupPerf: '性能浮层',
        ctrlPrivacyScreenShort: '隐私屏',
        ctrlBitrateCap: '码率上限',
        ctrlPerfHint: '关闭：远端画面零遮挡（排查卡顿时可开启 HUD 查看帧率与延迟）',
        devicesTitle: '我的设备',
        devicesSub: '管理远程 PiuLink 主机、邀请链接 P2P 直连、屏幕与多窗口串流',
        pasteInvite: '粘贴邀请链接',
        addHost: '+ 添加主机',
        firstTimeTitle: '首次连接设备',
        firstTimeHint: '未授权主机需先完成设备指纹验证与授权，再拉取远程应用列表。',
        activeStreams: '运行中的串流窗口',
        refresh: '刷新',
        remoteApps: '远程应用',
        remoteDisplays: '可用屏幕',
        localHostTitle: '本机被控端',
        localHostSub: 'Linux 单一整合端内置被控服务：启停、模式切换、远程邀请与设备授权',
        startHost: '启动被控端',
        stopHost: '停止',
        hostServiceStatus: '服务与会话模式',
        hostRemoteCodeCard: '本机远控码与临时密码',
        hostRemoteCodeHint: '将 9 位本机远控码与临时密码（或永久访问密码）提供给控制端即可快速直连。',
        remoteCodeLabel: '本机远控码（9 位）',
        remoteCodeSubHint: '与本机身份绑定的 9 位数字远控码',
        tempPasswordLabel: '临时密码',
        tempPasswordSubHint: '6 位随机临时密码，可随时刷新；也可在下方设置永久访问密码',
        rotateTempPassword: '刷新',
        hostInviteCard: '远程邀请链接 (P2P)',
        enableInvite: '开启邀请',
        rotateInvite: '轮换',
        disableInvite: '关闭',
        copy: '复制',
        accessPasswordCard: '连接访问密码',
        accessPasswordHint: '远程设备首次连接需验证证书与连接访问密码，或在主机端弹窗确认授权。',
        setPassword: '保存密码',
        clearPassword: '清除',
        authModalTitle: '主机连接授权',
        authWaitingTitle: '正在等待主机确认…',
        authorizeBtn: '验证并授权',
        pendingApprovalsTitle: '待确认设备连接',
        pairedPeersTitle: '已连接设备',
        sshPendingTitle: '待批准 SSH 请求',
        sshTitle: 'SSH 终端与文件浏览',
        sshSub: '管理 SSH 配置并执行远程命令或列出目录',
        saveProfile: '保存 SSH 配置',
        runCmd: '执行',
        filesTitle: '文件传输',
        filesSub: '通过 Companion mTLS 双向传输文件：上传本地文件、浏览远端目录并下载到本机',
        clearFinished: '清理已完成',
        enqueueFile: '加入队列',
        uploadFileNow: '立即上传',
        browseRemoteBtn: '浏览远端目录',
        uploadCardTitle: '上传本地文件到远端主机 (mTLS)',
        remoteBrowserTitle: '远端电脑文件浏览（点击下载到 ~/Downloads/PiuLink/）',
        remoteParentDir: '返回上级',
        transferHistoryTitle: '传输记录与队列',
        ctrlPrivacyScreen: '隐私屏（隐藏被控端）',
        ctrlLockDisconnect: '断开后锁定主机',
        ctrlApplyBitrate: '应用码率',
        ctrlMute: '静音',
        ctrlViewOnly: '仅观看',
        ctrlStats: 'HUD',
        ctrlFullscreen: '全屏',
        ctrlInStreamFiles: '串流内文件传输',
        ctrlDisconnect: '断开',
        ctrlBuiltInShortcuts: '快捷组合键',
        ctrlCustomShortcuts: '自定义快捷键',
        ctrlAddShortcut: '+ 添加快捷键',
        settingsTitle: '设置',
        settingsSub: '配置打洞服务器及默认分辨率、帧率、码率、编码格式与剪贴板同步',
        saveSettings: '保存串流设置',
        rendezvousTitle: '打洞服务器（支持多个，每行一个，并发优先取最快）',
        rendezvousHint: '客户端解析/打洞与本机被控端发布将同时并发连接以下服务器，谁先通就用谁。',
        rendezvousSave: '保存',
        rendezvousReset: '恢复默认',
        diagTitle: '诊断与更新',
        diagSub: '检查本机 Wayland/X11、播放器、被控端组件与版本信息',
        addHostTitle: '添加远程主机',
        pasteInviteTitle: '解析并保存邀请链接 (P2P)',
        cancel: '取消',
        save: '保存',
        parseAndSave: '解析并添加'
      }},
      'en-US': {{
        syncClipboard: 'Sync clipboard text while streaming',
        syncClipboardHint: 'From the next connection, share newly copied text both ways during a single active stream. This may include sensitive data.',
        hostVddHint: "Use the Linux VKMS driver for a separate virtual desktop or a headless host.",
        hostVddTitle: "Displays and virtual screens",
        prefCaptureSystemKeys: "Send system shortcuts in fullscreen",
        prefCaptureSystemKeysHint: "Send Alt+Tab, Super and other system shortcuts to the host.",
        prefCursorScale: "Pointer size",
        prefCursorScaleHint: "Scale the pointer in the streaming window (1%–200%, default 100%).",
        prefLockOnDisconnect: "Lock the host on disconnect",
        prefLockOnDisconnectHint: "Lock the remote computer when the session ends.",
        prefPrivacyScreen: "Privacy screen",
        prefPrivacyScreenHint: "Turn off physical displays and leave only the virtual screen active during streaming.",
        prefSmartSuperScreen: "Automatically match the virtual screen",
        prefSmartSuperScreenHint: "Match the virtual screen to your local resolution and aspect ratio when supported.",
        superScreenMetaHint: "Configure the virtual screen, privacy screen, automatic locking and shortcut forwarding.",
        superScreenMetaTitle: "Virtual screen and session controls",
        placeholder_remoteTarget: "9-digit remote code, invite link or IP address",
        placeholder_remotePassword: "Temporary or permanent password (optional for trusted devices)",
        placeholder_shortcutName: "Custom name (e.g. Copy)",
        placeholder_temporaryPassword: "Temporary password (4–32 characters)",
        placeholder_generatedInvitation: "Set an access password to generate an invitation",
        placeholder_accessPassword: "Access password",
        placeholder_sshName: "Name (e.g. Workstation)",
        placeholder_address: "Host IP address or domain",
        placeholder_username: "Username",
        placeholder_port: "Port",
        placeholder_command: "Remote command",
        placeholder_hostName: "Host name (e.g. My Desktop)",
        placeholder_addTarget: "9-digit remote code, invitation or LAN IP (e.g. 192.168.1.50)",
        placeholder_httpPort: "HTTP port (default 48989)",
        placeholder_macAddress: "MAC address (optional, for Wake-on-LAN)",
        placeholder_nickname: "Device nickname (optional)",
        placeholder_inviteTarget: "9-digit remote code, invitation or LAN IP",
        placeholder_connectionPassword: "Connection password",
        rotateOnce: "After each use",
        rotate5: "Every 5 minutes",
        rotate10: "Every 10 minutes",
        rotateSpecified: "Custom interval",
        rotateNever: "Never",
        customOption: "Custom",
        resMatch: "Match client (fill screen)",
        onboardButton: "Getting started",
        vddDriver: "Linux virtual display driver (VKMS)",
        vddCreate: "Create virtual screen",
        vddRemove: "Remove virtual screen",
        vddInstall: "Copy VKMS install command",
        vddInventory: "Available displays",
        audioSetup: "Virtual audio and input drivers",
        audioInstall: "Copy install command",
        audioSpeakerInstall: "Copy virtual speaker command",
        inputPermission: "Copy permissions command",
        saveSimple: "Save",
        rotationChoice: "Rotation policy",
        rotationHelp: "Choose when to rotate the temporary password. The default is after each use.",
        hostSaving: "Saving host…",
        parsingInvitation: "Reading invitation…",
        approvalWait: "Waiting for host approval. You can also enter the connection password. Three incorrect attempts end the connection.",
        rememberPasswordLocal: "Remember this password on this device",
        historyTitle: "Connection history · 9-digit codes",
        clearCodes: "Clear history",
        closeModal: "Close",
        guideHeading: "PiuLink Host · Getting started",
        skipGuide: "Skip guide",
        guidePrevious: "← Previous",
        guideNext: "Next →",
        suiteSubtitle: 'Linux Integrated Suite',
        navDevices: 'Devices',
        navLocalHost: 'Local Host',
        navSsh: 'SSH Terminal',
        navFiles: 'File Transfer',
        navSettings: 'Settings',
        navDiag: 'Diagnostics',
        navDiagShort: 'Self-Check',
        roleRemote: 'Control Remote',
        roleHost: 'Local Host',
        roleGeneral: 'General & Diag',
        subStreamNet: 'Video & Network',
        subHostService: 'Host Service & Auth',
        settingsStreamMetaTitle: 'Video, FPS & Audio',
        prefResolution: 'Resolution (W × H)',
        prefResolutionHint: 'Default stream resolution when connecting to remote hosts',
        prefFps: 'Frame Rate Cap (FPS)',
        prefFpsHint: 'Target stream refresh rate',
        prefBitrate: 'Target Bitrate (kbps)',
        prefBitrateHint: 'Higher bitrate improves sharpness; 20000+ kbps recommended on LAN',
        prefCodec: 'Video Codec',
        prefCodecHint: 'Prefer a codec supported by hardware encode/decode',
        prefAudio: 'Audio Channels',
        prefAudioHint: 'Remote audio channel layout',
        prefPacing: 'Frame Pacing',
        prefPacingHint: 'Balance between lowest latency and smoothest video',
        prefHdrHint: 'Enable 10-bit HDR streaming on supported displays and encoders',
        hostSessionMode: 'Capture Session Mode',
        hostSessionModeHint: 'Switch between Desktop / Niri / Headless for your environment',
        hostInviteMetaHint: 'Enable P2P invite links for cross-network direct connections.',
        sshExecTitle: 'Remote Command Execution',
        sshExecHint: 'Pick a saved SSH host and run commands to view output.',
        diagReportLabel: 'Local Environment Self-Check',
        toggleTheme: 'Toggle Theme',
        remoteControlTitle: 'Remote Control',
        scanLanBtn: 'Scan LAN',
        lanDiscoverTitle: 'Discovered LAN Hosts',
        connHistoryBtn: 'History',
        roleStepControl: 'Control another PC',
        roleStepHost: 'Let others control this PC',
        heroCodePill: '9-Digit Code · Temp / Fixed Password',
        heroConnectTitle: 'Connect to another computer',
        heroConnectGuide: 'Find the Remote Code and Temporary Password on the other PC\'s PiuLink home screen and enter them below.',
        heroConnectBtn: 'Connect ↗',
        heroRememberPwd: 'Remember password for this device (saved locally)',
        devicesSectionTip: 'Click Connect to start · Open apps, wake, or remove from each card',
        emptyHostsTitle: 'No saved devices yet',
        emptyHostsDesc: 'Enter a 9-digit remote code above, or click the button to add a LAN host.',
        hostStatusReady: 'Ready',
        homeHostHint: 'Share the remote code and temporary password to let others connect.',
        homeRemoteCodeLabel: 'Remote Code',
        rotationPolicyLabel: 'Rotation',
        fixedPwdLabel: 'Fixed Password',
        editBtn: 'Edit',
        homeHostShareTip: 'Copy the invite link for direct cross-network connection',
        copyInviteLink: 'Copy Invite Link',
        hostCenterLink: 'Local Host Center',
        prefAdvancedTitle: 'Advanced Video Options (Pacing / HDR / Cursor)',
        prefAdvancedHint: 'Configured for best compatibility by default · Expand only if needed',
        prefsStickyNote: 'Click Save to apply on next connection (active stream bitrate syncs immediately)',
        ctrlGroupCommon: 'Common',
        ctrlGroupVideo: 'Video & Quality',
        ctrlGroupInput: 'Mouse & Keyboard',
        ctrlGroupTools: 'Session Tools',
        ctrlGroupPerf: 'Performance HUD',
        ctrlPrivacyScreenShort: 'Privacy',
        ctrlBitrateCap: 'Bitrate Cap',
        ctrlPerfHint: 'Off: zero occlusion on remote screen (toggle HUD when diagnosing stutter)',
        devicesTitle: 'My Devices',
        devicesSub: 'Manage remote PiuLink hosts, P2P invite links, displays, and multi-window streaming',
        pasteInvite: 'Paste Invite',
        addHost: '+ Add Host',
        firstTimeTitle: 'First-Time Access',
        firstTimeHint: 'Authorize a new host via Companion fingerprint probe before fetching apps.',
        activeStreams: 'Active Stream Windows',
        refresh: 'Refresh',
        remoteApps: 'Remote Apps',
        remoteDisplays: 'Displays',
        localHostTitle: 'Local Host',
        localHostSub: 'Built-in Linux Integrated Suite host controls: start/stop, mode, invite & device approval',
        startHost: 'Start Host',
        stopHost: 'Stop',
        hostServiceStatus: 'Service & Session Mode',
        hostRemoteCodeCard: 'Remote Code & Temporary Password',
        hostRemoteCodeHint: 'Share the 9-digit remote code and temporary password (or permanent access password) to connect directly.',
        remoteCodeLabel: 'Remote Code (9 digits)',
        remoteCodeSubHint: 'Deterministic 9-digit code bound to this host',
        tempPasswordLabel: 'Temporary Password',
        tempPasswordSubHint: '6-char random password, rotatable anytime; permanent password can also be set below',
        rotateTempPassword: 'Rotate',
        hostInviteCard: 'Remote Invite Link (P2P)',
        enableInvite: 'Enable Invite',
        rotateInvite: 'Rotate',
        disableInvite: 'Disable',
        copy: 'Copy',
        accessPasswordCard: 'Host Access Password',
        accessPasswordHint: 'First-time remote connections verify the device certificate and access password, or require approval on the host.',
        setPassword: 'Save Password',
        clearPassword: 'Clear',
        authModalTitle: 'Host Access Authorization',
        authWaitingTitle: 'Waiting for host approval…',
        authorizeBtn: 'Verify & Authorize',
        pendingApprovalsTitle: 'Pending Device Approvals',
        pairedPeersTitle: 'Paired Devices',
        sshPendingTitle: 'Pending SSH Requests',
        sshTitle: 'SSH Terminal & SFTP',
        sshSub: 'Manage SSH profiles and run remote commands or directory listings',
        saveProfile: 'Save SSH Profile',
        runCmd: 'Run',
        filesTitle: 'File Transfer',
        filesSub: 'Bidirectional Companion mTLS file transfer: upload local files and browse/download from remote PC',
        clearFinished: 'Clear Finished',
        enqueueFile: 'Enqueue',
        uploadFileNow: 'Upload Now',
        browseRemoteBtn: 'Browse Remote',
        uploadCardTitle: 'Upload Local File to Remote Host (mTLS)',
        remoteBrowserTitle: 'Remote PC File Browser (Downloads to ~/Downloads/PiuLink/)',
        remoteParentDir: 'Parent Folder',
        transferHistoryTitle: 'Transfer History & Queue',
        ctrlPrivacyScreen: 'Privacy Screen (Blank Host)',
        ctrlLockDisconnect: 'Lock Host on Disconnect',
        ctrlApplyBitrate: 'Set Bitrate',
        ctrlMute: 'Mute',
        ctrlViewOnly: 'View Only',
        ctrlStats: 'HUD',
        ctrlFullscreen: 'Fullscreen',
        ctrlInStreamFiles: 'In-Stream File Transfer',
        ctrlDisconnect: 'Disconnect',
        ctrlBuiltInShortcuts: 'Quick Key Chords',
        ctrlCustomShortcuts: 'Custom Shortcuts',
        ctrlAddShortcut: '+ Add Shortcut',
        settingsTitle: 'Settings',
        settingsSub: 'Configure rendezvous servers, resolution, FPS, bitrate, codec, HDR, and audio',
        saveSettings: 'Save Stream Settings',
        rendezvousTitle: 'Rendezvous Servers (multiple supported, one per line, concurrent race)',
        rendezvousHint: 'Client connect and Local Host publish race all listed servers concurrently and use the fastest.',
        rendezvousSave: 'Save',
        rendezvousReset: 'Restore Defaults',
        diagTitle: 'Diagnostics & Updates',
        diagSub: 'Inspect Wayland/X11 session, player, local host, and version info',
        addHostTitle: 'Add Remote Host',
        pasteInviteTitle: 'Parse & Save Invite Link (P2P)',
        cancel: 'Cancel',
        save: 'Save',
        parseAndSave: 'Parse & Add'
      }}
    }};

    function updateSettingsScopeHint(role) {{
      if (role) CURRENT_SETTINGS_ROLE = role;
      const el = document.getElementById('pl-settings-scope-hint-text');
      if (!el) return;
      const isZh = CURRENT_LANG.startsWith('zh');
      if (CURRENT_SETTINGS_ROLE === 'remote') {{
        el.textContent = isZh
          ? '「控制远端」决定你用本机连接其他电脑时的画面、声音与键鼠体验；修改后点底部保存即可生效。'
          : '"Control Remote" configures video, audio, and input when connecting to other computers; click Save below to apply.';
      }} else if (CURRENT_SETTINGS_ROLE === 'host') {{
        el.textContent = isZh
          ? '「本机被控」决定别人连接这台电脑时的安全、画质与网络策略；一般保持默认即可，建议先设置一个固定密码。'
          : '"Local Host" configures security, capture, and access policies when others connect to this computer; setting a fixed password is recommended.';
      }} else {{
        el.textContent = isZh
          ? '「通用与诊断」包含外观主题、连接自查、日志反馈与版本更新；遇到连不上时，先来这里做一次设备自查。'
          : '"General & Diagnostics" includes self-check, environment diagnostics, and updates; run a self-check here first if a connection fails.';
      }}
    }}

    function applyI18n() {{
      const dict = CURRENT_LANG.startsWith('en') ? I18N['en-US'] : I18N['zh-CN'];
      document.documentElement.lang = CURRENT_LANG;
      document.querySelectorAll('[data-i18n]').forEach(el => {{
        const k = el.getAttribute('data-i18n');
        if (dict[k]) el.textContent = dict[k];
      }});
      document.querySelectorAll('[data-i18n-placeholder]').forEach(el => {{
        const key = el.getAttribute('data-i18n-placeholder');
        if (dict[key]) el.placeholder = dict[key];
      }});
      updateSettingsScopeHint();
    }}

    function applyTheme(mode) {{
      CURRENT_THEME = mode === 'dark' ? 'dark' : 'light';
      document.documentElement.setAttribute('data-theme', CURRENT_THEME);
      const root = document.getElementById('piulink-app');
      if (root) root.setAttribute('data-theme', CURRENT_THEME);
    }}

    function toast(msg, isError) {{
      const el = document.getElementById('pl-toast');
      if (!el) return;
      el.textContent = msg;
      el.className = 'pl-toast show' + (isError ? ' error' : '');
      clearTimeout(el._t);
      el._t = setTimeout(() => {{ el.className = 'pl-toast'; }}, 3500);
    }}

    async function api(path, body, signal) {{
      if (!TOKEN) {{
        throw new Error('Offline bundle mode');
      }}
      const res = await fetch('/api/' + path, {{
        method: body === undefined ? 'GET' : 'POST',
        headers: {{
          'X-PiuLink-Token': TOKEN,
          'Content-Type': 'application/json'
        }},
        body: body === undefined ? undefined : JSON.stringify(body),
        signal
      }});
      const rawText = await res.text();
      let data = {{}};
      let parseErr = null;
      if (rawText && rawText.trim().length > 0) {{
        try {{
          data = JSON.parse(rawText);
        }} catch (e) {{
          parseErr = e;
        }}
      }}
      if (!res.ok) {{
        throw new Error((data && data.error) || ('HTTP ' + res.status));
      }}
      if (parseErr) {{
        throw new Error('Invalid JSON response from /api/' + path);
      }}
      return data;
    }}

    // Tab & V6.6 Settings 3-Scope Role switching
    function switchTab(tab) {{
      if (!tab) return;
      document.querySelectorAll('.pl-tab').forEach(s => s.classList.toggle('active', s.id === 'tab-' + tab));

      const isSettingsScope = tab === 'settings' || tab === 'local-host' || tab === 'ssh' || tab === 'diagnostics';
      const chrome = document.getElementById('pl-settings-chrome');
      if (chrome) chrome.classList.toggle('visible', isSettingsScope);

      // Highlight top bar & nav buttons
      document.querySelectorAll('.pl-nav-btn').forEach(b => {{
        const bt = b.getAttribute('data-tab');
        if (b.hasAttribute('data-top-settings')) {{
          b.classList.toggle('active', tab === 'settings' || tab === 'local-host' || tab === 'ssh');
          b.classList.toggle('on', tab === 'settings' || tab === 'local-host' || tab === 'ssh');
        }} else {{
          const isMatch = bt === tab;
          b.classList.toggle('active', isMatch);
          b.classList.toggle('on', isMatch);
        }}
      }});

      // Sync 3-scope role switcher & contextual sub-tabs
      const role = tab === 'settings' ? 'remote' : (tab === 'diagnostics' ? 'general' : 'host');
      document.querySelectorAll('.roleseg button').forEach(b => {{
        const target = b.getAttribute('data-role-switch');
        const on = (role === 'remote' && target === 'settings')
          || (role === 'host' && target === 'local-host')
          || (role === 'general' && target === 'diagnostics');
        b.classList.toggle('on', on);
      }});

      const subRemote = document.getElementById('pl-subtabs-remote');
      const subHost = document.getElementById('pl-subtabs-host');
      const subGeneral = document.getElementById('pl-subtabs-general');
      if (subRemote) subRemote.hidden = role !== 'remote';
      if (subHost) {{
        subHost.hidden = role !== 'host';
        subHost.querySelectorAll('button').forEach(b => {{
          b.classList.toggle('on', b.getAttribute('data-role-switch') === tab);
        }});
      }}
      if (subGeneral) subGeneral.hidden = role !== 'general';
      updateSettingsScopeHint(role);

      if (tab === 'local-host') refreshLocalHost();
      if (tab === 'diagnostics') refreshDiagnostics();
      if (tab === 'ssh') refreshSsh();
      if (tab === 'files') refreshFiles();
      if (tab === 'settings') refreshPrefs();
    }}

    document.querySelectorAll('.pl-nav-btn').forEach(btn => {{
      btn.addEventListener('click', () => {{
        switchTab(btn.getAttribute('data-tab'));
      }});
    }});

    document.querySelectorAll('[data-role-switch]').forEach(btn => {{
      if (btn.classList.contains('pl-nav-btn')) return;
      btn.addEventListener('click', () => {{
        switchTab(btn.getAttribute('data-role-switch'));
      }});
    }});

    document.getElementById('btn-toggle-theme').addEventListener('click', async () => {{
      applyTheme(CURRENT_THEME === 'dark' ? 'light' : 'dark');
      if (TOKEN) {{
        try {{
          await api('ui-prefs', {{ theme: CURRENT_THEME, language: CURRENT_LANG }});
        }} catch (e) {{
          toast((e && e.message) || 'Failed to save theme preference', true);
        }}
      }}
    }});

    document.getElementById('btn-toggle-lang').addEventListener('click', async () => {{
      CURRENT_LANG = CURRENT_LANG.startsWith('en') ? 'zh-CN' : 'en-US';
      applyI18n();
      if (TOKEN) {{
        try {{
          await api('ui-prefs', {{ theme: CURRENT_THEME, language: CURRENT_LANG }});
        }} catch (e) {{
          toast((e && e.message) || 'Failed to save language preference', true);
        }}
      }}
    }});

    function closeAuthModal() {{
      AUTH_FLOW_GEN += 1;
      PENDING_AUTH_UUID = null;
      AUTH_WRONG_PW_ATTEMPTS = 0;
      if (AUTH_WAIT_ABORT) {{
        try {{ AUTH_WAIT_ABORT.abort(); }} catch (_e) {{}}
        AUTH_WAIT_ABORT = null;
      }}
      document.getElementById('modal-authorize').style.display = 'none';
      document.getElementById('auth-password-input').value = '';
    }}

    async function runAuthorizeHost(uuid, password) {{
      const isZh = CURRENT_LANG.startsWith('zh');
      if (password !== undefined && password !== null) {{
        // Concurrent password verification while approval may be pending
        const gen = AUTH_FLOW_GEN;
        const pwdBtn = document.getElementById('btn-submit-auth-password');
        const origLabel = pwdBtn ? pwdBtn.textContent : '';
        if (pwdBtn) {{
          pwdBtn.disabled = true;
          pwdBtn.textContent = isZh ? '正在验证密码…' : 'Verifying password…';
        }}
        let res;
        const rememberEl = document.getElementById('auth-remember-password');
        const rememberPassword = !!(rememberEl && rememberEl.checked);
        try {{
          res = await api('hosts/authorize', {{
            uuid,
            password,
            rememberPassword,
            requestApproval: false
          }});
        }} finally {{
          if (pwdBtn) {{
            pwdBtn.disabled = false;
            pwdBtn.textContent = origLabel;
          }}
        }}
        if (gen !== AUTH_FLOW_GEN) return res;
        if (res.readyForAppList) {{
          closeAuthModal();
          toast((isZh ? '已授权 ' : 'Authorized ') + res.name);
          await refreshHosts();
        }} else if (res.status === 'PasswordRejected') {{
          AUTH_WRONG_PW_ATTEMPTS += 1;
          if (AUTH_WRONG_PW_ATTEMPTS >= MAX_AUTH_PW_ATTEMPTS) {{
            closeAuthModal();
            toast(
              isZh
                ? '连接密码连续错误 3 次，已中止连接。'
                : '3 consecutive wrong passwords — connection aborted.',
              true
            );
          }} else {{
            const left = MAX_AUTH_PW_ATTEMPTS - AUTH_WRONG_PW_ATTEMPTS;
            document.getElementById('auth-modal-hint').textContent = isZh
              ? `连接密码不正确，还可重试 ${{left}} 次（连续错误 3 次将中止连接）。`
              : `Incorrect password (${{left}} attempt(s) left before abort).`;
            document.getElementById('auth-password-input').value = '';
          }}
        }} else if (res.status === 'Declined' || res.status === 'Denied') {{
          closeAuthModal();
          toast(isZh ? '主机已拒绝此次连接请求。' : 'Host denied the connection request.', true);
        }} else {{
          closeAuthModal();
          toast('Authorization status: ' + (res.status || 'declined'), true);
        }}
        return res;
      }}

      // Unified waiting + password flow: immediately show modal & wait for owner approval with no short timeout
      closeAuthModal();
      const gen = AUTH_FLOW_GEN;
      PENDING_AUTH_UUID = uuid;
      AUTH_WRONG_PW_ATTEMPTS = 0;
      const waitingBanner = document.getElementById('auth-waiting-banner');
      if (waitingBanner) waitingBanner.style.display = 'flex';
      document.getElementById('auth-waiting-title').textContent = isZh
        ? '正在等待主机确认…'
        : 'Waiting for host approval…';
      document.getElementById('auth-modal-hint').textContent = isZh
        ? '正在等待主机确认，也可以直接输入连接密码完成授权（连续错误 3 次将中止连接）。'
        : 'Waiting for host approval. You can also enter the host access password (3 wrong attempts abort).';
      document.getElementById('auth-password-input').value = '';
      document.getElementById('modal-authorize').style.display = 'flex';

      const controller = typeof AbortController !== 'undefined' ? new AbortController() : null;
      AUTH_WAIT_ABORT = controller;
      try {{
        const res = await api(
          'hosts/authorize',
          {{ uuid, requestApproval: true }},
          controller ? controller.signal : undefined
        );
        if (gen !== AUTH_FLOW_GEN) return res;
        if (res.readyForAppList) {{
          closeAuthModal();
          toast((isZh ? '已授权 ' : 'Authorized ') + res.name);
          await refreshHosts();
        }} else if (res.status === 'Declined' || res.status === 'Denied') {{
          closeAuthModal();
          toast(isZh ? '主机已拒绝此次连接请求。' : 'Host denied the connection request.', true);
        }} else if (res.status === 'PasswordRequired') {{
          if (waitingBanner) waitingBanner.style.display = 'none';
          document.getElementById('auth-modal-hint').textContent = isZh
            ? '请输入对方主机的连接密码以完成授权（连续错误 3 次将中止连接）。'
            : 'Enter the host access password to authorize (3 wrong attempts abort).';
        }} else if (res.status !== 'Cancelled') {{
          closeAuthModal();
          toast('Authorization status: ' + (res.status || 'declined'), true);
        }}
        return res;
      }} catch (err) {{
        if (gen !== AUTH_FLOW_GEN) return null;
        if (err && err.name === 'AbortError') return null;
        closeAuthModal();
        throw err;
      }}
    }}

    // First-time Authorize & Connect button contract
    const authBtn = document.querySelector('[data-act="authorize-and-connect"]');
    if (authBtn) {{
      authBtn.addEventListener('click', async () => {{
        const payload = {{ type: 'authorize-and-connect' }};
        window.dispatchEvent(new CustomEvent('piulink:authorize-and-connect', {{ detail: payload }}));
        if (window.ipc && typeof window.ipc.postMessage === 'function') {{
          window.ipc.postMessage(JSON.stringify(payload));
        }}
        const status = document.getElementById('piulink-auth-status');
        if (status) {{
          status.textContent = CURRENT_LANG.startsWith('zh')
            ? '正在请求设备授权并连接…'
            : 'Requesting device authorization and connection…';
        }}
        const unpaired = HOSTS.find(h => h.pairState !== 'paired');
        if (unpaired && TOKEN) {{
          try {{
            await runAuthorizeHost(unpaired.uuid);
          }} catch (e) {{
            toast(e.message, true);
          }}
        }}
      }});
    }}

    async function refreshHosts() {{
      if (!TOKEN) return;
      HOSTS = await api('hosts');
      const firstTimeBanner = document.getElementById('first-time-access');
      if (firstTimeBanner) {{
        const hasUnpaired = HOSTS.some(h => h.pairState !== 'paired');
        firstTimeBanner.style.display = hasUnpaired ? '' : 'none';
      }}
      const grid = document.getElementById('hosts-grid');
      const countPill = document.getElementById('hosts-count-pill');
      const fileSel = document.getElementById('file-target-host');
      const isZh = CURRENT_LANG.startsWith('zh');
      if (countPill) countPill.textContent = String(HOSTS.length);
      grid.innerHTML = '';
      if (fileSel) fileSel.innerHTML = '';
      if (!HOSTS.length) {{
        grid.innerHTML = `
          <div class="v6-dev-empty">
            <span class="v6-dev-empty-icon">${{ICON_MONITOR_SVG}}</span>
            <div class="v6-dev-empty-copy">
              <strong>${{isZh ? '还没有保存的设备' : 'No saved devices yet'}}</strong>
              <small>${{isZh ? '可在上方输入对方 9 位远控码直连，或点击右侧按钮手动添加局域网主机。' : 'Enter a 9-digit remote code above, or click the button to add a LAN host.'}}</small>
            </div>
            <button type="button" class="p-btn p-tint pl-mini-btn" data-empty-add="1">${{isZh ? '+ 添加主机' : '+ Add Host'}}</button>
          </div>
        `;
        const emptyAdd = grid.querySelector('[data-empty-add]');
        if (emptyAdd) {{
          emptyAdd.addEventListener('click', () => {{
            const m = document.getElementById('modal-add-host');
            if (m) m.style.display = 'flex';
          }});
        }}
      }}
      HOSTS.forEach(h => {{
        if (fileSel) {{
          const opt = document.createElement('option');
          opt.value = h.uuid;
          opt.textContent = h.name + ' (' + (h.manualAddress || h.localAddress || '-') + ')';
          fileSel.appendChild(opt);
        }}
        const rawAddr = h.manualAddress || h.localAddress || h.remoteAddress || '';
        const endpointLabel = rawAddr
          ? `${{rawAddr}}:${{Number(h.httpPort) || 48989}}`
          : (isZh ? 'P2P 跨网直连' : 'P2P Direct');
        const paired = h.pairState === 'paired';
        const card = document.createElement('div');
        card.className = 'pl-card pl-host-card';
        card.innerHTML = `
          <div class="v6-dev-head">
            <span class="v6-dev-thumb">${{ICON_MONITOR_SVG}}</span>
            <div class="v6-dev-meta">
              <div class="pl-row-between">
                <strong>${{escapeHtml(h.name)}}</strong>
                <span class="pl-badge ${{paired ? 'ok' : 'warn'}}">${{paired ? (isZh ? '已授权' : 'Paired') : (isZh ? '待授权' : 'Unpaired')}}</span>
              </div>
              <div class="pl-muted" style="font-size:12px;margin-top:2px;">${{escapeHtml(endpointLabel)}}</div>
            </div>
          </div>
          <div class="pl-actions" style="margin-top:8px;">
            ${{paired
              ? `<button class="p-btn p-primary pl-mini-btn" data-open-host="${{escapeHtml(h.uuid)}}">${{isZh ? '连接' : 'Connect'}}</button>`
              : `<button class="p-btn p-primary pl-mini-btn" data-auth-host="${{escapeHtml(h.uuid)}}">${{isZh ? '授权并连接' : 'Authorize &amp; Connect'}}</button>`}}
            <button class="p-btn pl-mini-btn" data-wake-host="${{escapeHtml(h.uuid)}}">WoL</button>
            <button class="p-btn pl-mini-btn" data-del-host="${{escapeHtml(h.uuid)}}">${{isZh ? '移除' : 'Remove'}}</button>
          </div>
        `;
        grid.appendChild(card);
      }});

      grid.querySelectorAll('[data-auth-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await runAuthorizeHost(b.getAttribute('data-auth-host'));
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      grid.querySelectorAll('[data-open-host]').forEach(b => b.addEventListener('click', () => openHostDetail(b.getAttribute('data-open-host'))));
      grid.querySelectorAll('[data-wake-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await api('hosts/wake', {{ uuid: b.getAttribute('data-wake-host') }});
          toast('Wake-on-LAN packet sent');
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      grid.querySelectorAll('[data-del-host]').forEach(b => b.addEventListener('click', async () => {{
        try {{
          await api('hosts/remove', {{ uuid: b.getAttribute('data-del-host') }});
          await refreshHosts();
        }} catch (e) {{ toast(e.message, true); }}
      }}));
      await refreshSessions();
    }}

    function currentClientScreenSize() {{
      const dpr = Math.max(1, Number(window.devicePixelRatio || 1));
      const rawW = (window.screen && window.screen.width) || window.innerWidth || 1920;
      const rawH = (window.screen && window.screen.height) || window.innerHeight || 1080;
      const width = Math.max(320, Math.min(7680, Math.floor((rawW * dpr) / 2) * 2));
      const height = Math.max(320, Math.min(7680, Math.floor((rawH * dpr) / 2) * 2));
      return {{ width, height }};
    }}

    async function openHostDetail(uuid) {{
      SELECTED_HOST = HOSTS.find(h => h.uuid === uuid);
      if (!SELECTED_HOST) return;
      const panel = document.getElementById('host-detail-panel');
      panel.style.display = 'block';
      document.getElementById('detail-host-title').textContent = SELECTED_HOST.name;
      const appsEl = document.getElementById('detail-apps-list');
      const dispEl = document.getElementById('detail-displays-list');
      appsEl.textContent = 'Loading apps...';
      dispEl.textContent = 'Loading displays...';
      try {{
        const apps = await api('hosts/apps', {{ uuid }});
        appsEl.innerHTML = '';
        (apps.apps || []).forEach(a => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          row.innerHTML = `<span>${{escapeHtml(a.title)}}</span><button class="p-btn p-primary pl-mini-btn">Stream</button>`;
          row.querySelector('button').addEventListener('click', async () => {{
            try {{
              const screen = currentClientScreenSize();
              const s = await api('stream/launch', {{
                uuid,
                appId: a.id,
                appTitle: a.title,
                clientWidth: screen.width,
                clientHeight: screen.height
              }});
              toast('Launched stream PID ' + s.pid);
              await refreshSessions();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          appsEl.appendChild(row);
        }});
      }} catch (e) {{ appsEl.textContent = e.message; }}
      try {{
        const inv = await api('hosts/displays', {{ uuid }});
        dispEl.innerHTML = '';
        (inv.displays || []).forEach(d => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          const tag = d.isVirtual ? '<span class="pl-badge super">超级屏 · 虚拟屏</span>' : (d.isPrimary ? '<span class="pl-badge ok">主屏</span>' : '');
          row.innerHTML = `<span>[${{Number(d.captureIndex) || 0}}] ${{escapeHtml(d.name)}} · ${{Number(d.width) || 0}}×${{Number(d.height) || 0}}@${{Number(d.refreshRate) || 0}}Hz</span>${{tag}}`;
          dispEl.appendChild(row);
        }});
      }} catch (e) {{ dispEl.textContent = e.message; }}
    }}

    const CTRL_BITRATE_DIRTY = new Map();
    const CTRL_BITRATE_REQ_GEN = new Map();
    const CTRL_BITRATE_APPLIED_GEN = new Map();
    let CTRL_BITRATE_EDIT_GEN = 0;
    let LAST_CTRL_SESSION_ID = '';
    let REFRESH_SESSIONS_GEN = 0;
    let PREFS_EDIT_GEN = 0;

    function activeControlSession() {{
      const sid = activeControlSessionId();
      if (!sid) return null;
      return ACTIVE_SESSIONS.find(s => s.sessionId === sid) || null;
    }}

    function syncInStreamControlsFromSession(session, force) {{
      if (!session) return;
      const ctrlBr = document.getElementById('ctrl-bitrate-select');
      if (ctrlBr && session.bitrateKbps) {{
        const draft = CTRL_BITRATE_DIRTY.get(session.sessionId);
        if (draft) {{
          if (force) {{
            if (!Array.from(ctrlBr.options).some(o => o.value === draft.value)) {{
              const opt = document.createElement('option');
              opt.value = draft.value;
              opt.textContent = (Number(draft.value) / 1000).toFixed(Number(draft.value) % 1000 === 0 ? 0 : 1) + ' Mbps';
              ctrlBr.appendChild(opt);
            }}
            ctrlBr.value = draft.value;
          }}
        }} else {{
          const brVal = String(session.bitrateKbps);
          if (!Array.from(ctrlBr.options).some(o => o.value === brVal)) {{
            const opt = document.createElement('option');
            opt.value = brVal;
            opt.textContent = (Number(session.bitrateKbps) / 1000).toFixed(session.bitrateKbps % 1000 === 0 ? 0 : 1) + ' Mbps';
            ctrlBr.appendChild(opt);
          }}
          ctrlBr.value = brVal;
        }}
      }}
      const ctrlPs = document.getElementById('ctrl-privacy-screen');
      if (ctrlPs && typeof session.privacyScreen === 'boolean') {{
        ctrlPs.checked = session.privacyScreen;
        const tile = ctrlPs.closest('.v6-ctrl-tile');
        if (tile) tile.classList.toggle('is-on', ctrlPs.checked);
      }}
      const ctrlLd = document.getElementById('ctrl-lock-disconnect');
      if (ctrlLd && typeof session.lockOnDisconnect === 'boolean') {{
        ctrlLd.checked = session.lockOnDisconnect;
      }}
    }}

    async function refreshSessions() {{
      if (!TOKEN) return;
      const reqGen = ++REFRESH_SESSIONS_GEN;
      const startMutGen = CTRL_SESSION_MUTATION_GEN;
      let list;
      try {{
        list = await api('stream/sessions');
        if (!Array.isArray(list)) {{
          if (list && Array.isArray(list.sessions)) {{
            list = list.sessions;
          }} else {{
            throw new Error('Invalid sessions response');
          }}
        }}
        if (!list.every(item => item && typeof item === 'object' && typeof item.sessionId === 'string')) {{
          throw new Error('Invalid session record in list');
        }}
      }} catch (e) {{
        if (reqGen !== REFRESH_SESSIONS_GEN) return;
        const isZh = CURRENT_LANG.startsWith('zh');
        toast(
          (isZh ? '刷新活动会话失败，已保留上次状态：' : 'Failed to refresh sessions (keeping last snapshot): ')
            + (e && e.message ? e.message : 'network error'),
          true
        );
        return;
      }}
      if (reqGen !== REFRESH_SESSIONS_GEN) return;
      for (const s of list) {{
        const conf = CTRL_BITRATE_CONFIRMED.get(s.sessionId);
        if (conf && conf.mutGen > startMutGen) {{
          s.bitrateKbps = conf.bitrateKbps;
          s.hasBitrateOverride = true;
        }}
      }}
      ACTIVE_SESSIONS = list;
      const runningIds = new Set(ACTIVE_SESSIONS.filter(s => s.running).map(s => s.sessionId));
      for (const sid of Array.from(CTRL_BITRATE_DIRTY.keys())) {{
        if (!runningIds.has(sid)) CTRL_BITRATE_DIRTY.delete(sid);
      }}
      for (const sid of Array.from(CTRL_BITRATE_REQ_GEN.keys())) {{
        if (!runningIds.has(sid)) CTRL_BITRATE_REQ_GEN.delete(sid);
      }}
      for (const sid of Array.from(CTRL_BITRATE_APPLIED_GEN.keys())) {{
        if (!runningIds.has(sid)) CTRL_BITRATE_APPLIED_GEN.delete(sid);
      }}
      for (const sid of Array.from(CTRL_BITRATE_CONFIRMED.keys())) {{
        if (!runningIds.has(sid)) CTRL_BITRATE_CONFIRMED.delete(sid);
      }}
      const bar = document.getElementById('active-sessions-bar');
      const wrap = document.getElementById('active-sessions-list');
      const panel = document.getElementById('stream-control-panel');
      const sel = document.getElementById('ctrl-session-select');
      if (!ACTIVE_SESSIONS.length) {{
        bar.style.display = 'none';
        if (panel) panel.style.display = 'none';
        LAST_CTRL_SESSION_ID = '';
        CTRL_BITRATE_DIRTY.clear();
        CTRL_BITRATE_REQ_GEN.clear();
        CTRL_BITRATE_APPLIED_GEN.clear();
        CTRL_BITRATE_CONFIRMED.clear();
        return;
      }}
      bar.style.display = 'block';
      wrap.innerHTML = '';
      const prevSel = sel ? sel.value : '';
      if (sel) sel.innerHTML = '';
      let hasRunning = false;
      ACTIVE_SESSIONS.forEach(s => {{
        if (s.running) hasRunning = true;
        if (sel && s.running) {{
          const opt = document.createElement('option');
          opt.value = s.sessionId;
          opt.textContent = `${{s.title}} (PID ${{s.pid}})`;
          sel.appendChild(opt);
        }}
        const chip = document.createElement('span');
        chip.className = 'pl-badge ' + (s.running ? 'ok' : '');
        chip.innerHTML = `${{escapeHtml(s.title)}} (PID ${{Number(s.pid) || 0}}) <button class="pl-x" data-stop="${{escapeHtml(s.sessionId)}}">×</button>`;
        chip.querySelector('button').addEventListener('click', async () => {{
          try {{
            await api('stream/stop', {{ sessionId: s.sessionId }});
          }} catch (e) {{
            toast(e.message || 'Failed to stop stream', true);
          }}
          await refreshSessions();
        }});
        wrap.appendChild(chip);
      }});
      if (sel && prevSel && Array.from(sel.options).some(o => o.value === prevSel)) {{
        sel.value = prevSel;
      }}
      if (panel) {{
        panel.style.display = hasRunning ? 'block' : 'none';
        if (hasRunning) {{
          const currentSid = activeControlSessionId();
          const sessionChanged = currentSid !== LAST_CTRL_SESSION_ID;
          LAST_CTRL_SESSION_ID = currentSid;
          syncInStreamControlsFromSession(activeControlSession(), sessionChanged);
          refreshCustomShortcuts().catch(() => {{}});
        }} else {{
          LAST_CTRL_SESSION_ID = '';
          CTRL_BITRATE_DIRTY.clear();
          CTRL_BITRATE_REQ_GEN.clear();
          CTRL_BITRATE_APPLIED_GEN.clear();
        }}
      }}
    }}

    function activeControlSessionId() {{
      const sel = document.getElementById('ctrl-session-select');
      if (sel && sel.value) return sel.value;
      const running = ACTIVE_SESSIONS.find(s => s.running);
      return running ? running.sessionId : '';
    }}

    async function sendStreamControl(payload, okMsg, explicitSessionId) {{
      const sessionId = explicitSessionId || activeControlSessionId();
      if (!sessionId) {{
        toast(CURRENT_LANG.startsWith('zh') ? '当前没有运行中的串流会话' : 'No active stream session', true);
        return false;
      }}
      try {{
        await api('stream/control', Object.assign({{ sessionId }}, payload));
        if (okMsg) toast(okMsg);
        return true;
      }} catch (e) {{
        toast(e.message, true);
        return false;
      }}
    }}

    async function refreshCustomShortcuts() {{
      if (!TOKEN) return;
      const reqSeq = ++CUSTOM_SHORTCUTS_REQ_SEQ;
      let res;
      try {{
        res = await api('shortcuts');
      }} catch (e) {{
        if (reqSeq !== CUSTOM_SHORTCUTS_REQ_SEQ) return;
        const errMsg = (e && e.message) ||
          (CURRENT_LANG.startsWith('zh') ? '加载自定义快捷键失败' : 'Failed to load custom shortcuts');
        if (errMsg !== CUSTOM_SHORTCUTS_LAST_ERR) {{
          CUSTOM_SHORTCUTS_LAST_ERR = errMsg;
          toast(errMsg, true);
        }}
        return;
      }}
      if (reqSeq !== CUSTOM_SHORTCUTS_REQ_SEQ) return;
      if (!res || !Array.isArray(res.shortcuts)) {{
        const errMsg = CURRENT_LANG.startsWith('zh') ? '自定义快捷键数据格式异常' : 'Invalid custom shortcuts payload';
        if (errMsg !== CUSTOM_SHORTCUTS_LAST_ERR) {{
          CUSTOM_SHORTCUTS_LAST_ERR = errMsg;
          toast(errMsg, true);
        }}
        return;
      }}
      CUSTOM_SHORTCUTS_LAST_ERR = '';
      CUSTOM_SHORTCUTS = res.shortcuts;
      const wrap = document.getElementById('custom-shortcuts-list');
      if (!wrap) return;
      wrap.innerHTML = '';
      CUSTOM_SHORTCUTS.forEach(sc => {{
        const chip = document.createElement('span');
        chip.className = 'pl-badge';
        chip.style.display = 'inline-flex';
        chip.style.alignItems = 'center';
        chip.style.gap = '6px';
        chip.innerHTML = `<button type="button" class="p-btn pl-mini-btn" style="padding:2px 8px;font-size:12px;" data-sc-send="${{escapeHtml(sc.id)}}">${{escapeHtml(sc.label)}}</button><button type="button" class="pl-x" data-sc-del="${{escapeHtml(sc.id)}}" title="Delete">×</button>`;
        chip.querySelector('[data-sc-send]').addEventListener('click', () => {{
          sendStreamControl(
            {{ command: 'sendKeyChord', vk: sc.vk, modifiers: sc.modifiers }},
            (CURRENT_LANG.startsWith('zh') ? '已发送快捷键: ' : 'Sent shortcut: ') + sc.label
          );
        }});
        chip.querySelector('[data-sc-del]').addEventListener('click', async () => {{
          try {{
            await api('shortcuts', {{ action: 'delete', id: sc.id }});
            await refreshCustomShortcuts();
          }} catch (e) {{ toast(e.message, true); }}
        }});
        wrap.appendChild(chip);
      }});
    }}

    function renderHomeTempPassword() {{
      const disp = document.getElementById('home-lh-temp-pw-display');
      const eyeBtn = document.getElementById('btn-home-lh-temp-pw-eye');
      if (disp) {{
        disp.dataset.raw = HOME_TEMP_PW_RAW;
        if (HOME_TEMP_PW_REVEALED && HOME_TEMP_PW_RAW) {{
          disp.textContent = HOME_TEMP_PW_RAW;
          disp.classList.remove('is-masked');
        }} else {{
          disp.textContent = '••••••';
          disp.classList.add('is-masked');
        }}
      }}
      if (eyeBtn) {{
        eyeBtn.innerHTML = HOME_TEMP_PW_REVEALED ? ICON_EYE_OFF_SVG : ICON_EYE_SVG;
      }}
    }}

    function syncHomeLocalHostCard(st) {{
      if (!st) return;
      const isZh = CURRENT_LANG.startsWith('zh');
      const rawCode = String(st.remoteCode || (st.rawStatus && st.rawStatus.remoteCode) || '').replace(/\D+/g, '');
      const formattedCode = rawCode.length === 9
        ? `${{rawCode.slice(0, 3)}} ${{rawCode.slice(3, 6)}} ${{rawCode.slice(6, 9)}}`
        : (rawCode || '--- --- ---');
      const codeEl = document.getElementById('home-lh-remote-code');
      if (codeEl) codeEl.textContent = formattedCode;

      HOME_TEMP_PW_RAW = st.tempPassword || (st.rawStatus && st.rawStatus.tempPassword) || '';
      renderHomeTempPassword();

      const statusPill = document.getElementById('home-lh-status-pill');
      const active = !!(st.serviceActive || st.companionReachable);
      if (statusPill) {{
        statusPill.textContent = active ? (isZh ? '已就绪' : 'Ready') : (isZh ? '未启动' : 'Stopped');
        statusPill.className = 'pl-badge ' + (active ? 'ok' : 'warn');
      }}

      const rotMode = st.tempPasswordRotationMode || (st.rawStatus && st.rawStatus.tempPasswordRotationMode) || 'afterUse';
      const homeRot = document.getElementById('home-lh-temp-pw-rotation');
      if (homeRot && Array.from(homeRot.options).some(o => o.value === rotMode)) {{
        homeRot.value = rotMode;
      }}

      const fixedEl = document.getElementById('home-lh-fixed-pw-state');
      if (fixedEl) {{
        fixedEl.textContent = st.accessPasswordConfigured
          ? (isZh ? '已设置' : 'Set')
          : (isZh ? '未设置' : 'Not set');
      }}

      const hostName = (st.rawStatus && (st.rawStatus.hostName || st.rawStatus.hostname || st.rawStatus.machineName))
        || (isZh ? '本机 Linux' : 'This Linux PC');
      const hnEl = document.getElementById('home-lh-hostname');
      if (hnEl) hnEl.textContent = hostName;

      const srvText = document.getElementById('home-lh-service-text');
      const srvLine = document.getElementById('home-lh-service-line');
      const dot = srvLine ? srvLine.querySelector('.v6-dot') : null;
      const invUrl = (st.inviteStatus && (st.inviteStatus.link || st.inviteStatus.inviteUrl || st.inviteStatus.url)) || '';
      HOME_INVITE_URL_RAW = invUrl;
      if (srvText) {{
        if (invUrl) {{
          srvText.textContent = isZh ? '邀请已开启 · 可跨网直连' : 'Invite active · P2P ready';
        }} else if (active) {{
          srvText.textContent = isZh ? '服务就绪' : 'Service ready';
        }} else {{
          srvText.textContent = isZh ? '被控服务未启动' : 'Host service stopped';
        }}
      }}
      if (dot) {{
        dot.className = 'v6-dot ' + (active ? 'is-ok' : 'is-warn');
      }}

      const trustedCount = Array.isArray(st.peers) ? st.peers.filter(p => p && p.trusted).length : 0;
      const trustEl = document.getElementById('home-lh-trusted-count');
      if (trustEl) {{
        trustEl.textContent = isZh ? `${{trustedCount}} 台已信任` : `${{trustedCount}} trusted`;
      }}
    }}

    async function refreshLocalHost() {{
      if (!TOKEN) return;
      let st;
      try {{
        st = await api('local-host/status');
      }} catch (e) {{
        toast(e.message || 'Failed to load local host status', true);
        return;
      }}
      const badges = document.getElementById('lh-status-badges');
      const mode = (st.rawStatus && st.rawStatus.sessionMode) || 'unknown';
      badges.innerHTML = `
        <span class="pl-badge ${{st.hostBinaryFound ? 'ok' : 'warn'}}">Host Binary: ${{st.hostBinaryFound ? 'Ready' : 'Missing'}}</span>
        <span class="pl-badge ${{st.serviceActive ? 'ok' : ''}}">systemd: ${{st.serviceActive ? 'Active' : 'Stopped'}}</span>
        <span class="pl-badge ${{st.companionReachable ? 'ok' : ''}}">Companion 48011: ${{st.companionReachable ? 'Online' : 'Offline'}}</span>
        <span class="pl-badge ok">Mode: ${{escapeHtml(mode)}}</span>
        <span class="pl-badge ${{st.accessPasswordConfigured ? 'ok' : ''}}" data-lh-pw-badge="1">Password: ${{st.accessPasswordConfigured ? 'Set' : 'Open'}}</span>
      `;
      document.querySelectorAll('[data-lh-mode]').forEach(b => {{
        b.classList.toggle('p-primary', b.getAttribute('data-lh-mode') === mode);
      }});

      const envStrip = document.getElementById('lh-env-strip');
      const env = (st.rawStatus && st.rawStatus.environment) || {{}};
      const vdd = st.virtualDisplay || env.virtualDisplay || {{}};
      const vmic = env.virtualMicrophone || {{}};
      const vspk = env.virtualSpeaker || {{}};
      if (envStrip) {{
        const pills = [
          [st.serviceActive ? '✓ systemd 运行中' : '○ systemd 未启动', st.serviceActive ? 'is-ok' : 'is-warn'],
          [env.waylandDisplay ? '✓ Wayland / PipeWire' : (env.x11Display ? '✓ X11 桌面' : '○ Headless'), (env.waylandDisplay || env.x11Display) ? 'is-ok' : ''],
          [env.vaapiAvailable ? '✓ VA-API 硬编' : '○ 软件编码', env.vaapiAvailable ? 'is-ok' : ''],
          [env.pipewireAvailable ? '✓ PipeWire 音频' : '○ 音频未就绪', env.pipewireAvailable ? 'is-ok' : 'is-warn'],
          [vdd.active ? '✓ VKMS 超级屏运行中' : (vdd.available ? '✓ VKMS 虚拟屏就绪' : '○ 无 VKMS 模块'), vdd.active ? 'is-ok' : (vdd.available ? '' : 'is-warn')],
          [vmic.ready ? '✓ 虚拟麦克风就绪' : '○ 虚拟麦待安装', vmic.ready ? 'is-ok' : 'is-warn'],
          [vspk.ready ? '✓ 虚拟扬声器就绪' : '○ 虚拟扬声器待安装', vspk.ready ? 'is-ok' : 'is-warn'],
          [st.companionReachable ? '✓ Companion 48011' : '○ Companion 离线', st.companionReachable ? 'is-ok' : 'is-warn'],
        ];
        envStrip.innerHTML = pills.map(([label, cls]) => `<span class="pl-env-pill ${{cls}}">${{escapeHtml(label)}}</span>`).join('');
      }}

      const vddStatusEl = document.getElementById('lh-vdd-status');
      const vddCreateBtn = document.getElementById('btn-lh-vdd-create');
      const vddRemoveBtn = document.getElementById('btn-lh-vdd-remove');
      const vddGuideBtn = document.getElementById('btn-lh-vdd-install-guide');
      const vddResSel = document.getElementById('lh-vdd-res');
      if (vddStatusEl) {{
        vddStatusEl.textContent = (vdd && vdd.message) || '等待检测到本机 piulink-linux-host';
      }}
      if (vddResSel && vdd && vdd.preferredWidth && vdd.preferredHeight) {{
        const key = `${{vdd.preferredWidth}}x${{vdd.preferredHeight}}@${{vdd.preferredFps || 60}}`;
        if ([...vddResSel.options].some(o => o.value === key)) vddResSel.value = key;
      }}
      if (vddCreateBtn) vddCreateBtn.disabled = !st.hostBinaryFound || (vdd && !vdd.available);
      if (vddRemoveBtn) vddRemoveBtn.disabled = !st.hostBinaryFound || !(vdd && vdd.active);
      if (vddGuideBtn) {{
        vddGuideBtn.style.display = (vdd && !vdd.available) ? '' : 'none';
        vddGuideBtn.dataset.cmd = env.vkmsInstallCommand || 'sudo apt install -y linux-modules-extra-$(uname -r) && sudo modprobe vkms';
      }}

      const vmicStatusEl = document.getElementById('lh-vmic-status');
      const vmicBadgeEl = document.getElementById('lh-vmic-badge');
      const vmicGuideBtn = document.getElementById('btn-lh-vmic-guide');
      if (vmicStatusEl) {{
        vmicStatusEl.textContent = vmic.message || (env.pipewireAvailable ? 'PipeWire / PulseAudio 虚拟麦克风依赖已就绪' : '请安装 pipewire-pulse 与 pulseaudio-utils 以启用远端虚拟麦克风');
      }}
      if (vmicBadgeEl) {{
        vmicBadgeEl.textContent = vmic.ready ? '已就绪' : '待安装';
        vmicBadgeEl.className = 'pl-badge ' + (vmic.ready ? 'ok' : '');
      }}
      if (vmicGuideBtn) {{
        vmicGuideBtn.dataset.cmd = vmic.installCommand || 'sudo apt install -y pipewire-pulse pulseaudio-utils';
        vmicGuideBtn.textContent = vmic.ready ? '复制依赖命令' : '复制安装命令';
        vmicGuideBtn.className = vmic.ready ? 'p-btn pl-mini-btn' : 'p-btn p-primary pl-mini-btn';
      }}

      const vspkStatusEl = document.getElementById('lh-vspeaker-status');
      const vspkBadgeEl = document.getElementById('lh-vspeaker-badge');
      const vspkGuideBtn = document.getElementById('btn-lh-vspeaker-guide');
      if (vspkStatusEl) {{
        vspkStatusEl.textContent = vspk.message || '安装 pipewire-pulse 与 pulseaudio-utils 后可通过 module-null-sink 创建虚拟扬声器输出';
      }}
      if (vspkBadgeEl) {{
        vspkBadgeEl.textContent = vspk.ready ? '已就绪' : '待安装';
        vspkBadgeEl.className = 'pl-badge ' + (vspk.ready ? 'ok' : '');
      }}
      if (vspkGuideBtn) {{
        vspkGuideBtn.dataset.cmd = vspk.ready
          ? (vspk.setupCommand || 'pactl load-module module-null-sink sink_name=piulink_virtual_speaker sink_properties=device.description=PiuLink_Virtual_Speaker')
          : (vspk.installCommand || 'sudo apt install -y pipewire-pulse pulseaudio-utils');
        vspkGuideBtn.textContent = vspk.ready ? '复制创建虚拟扬声器命令' : '复制安装命令';
        vspkGuideBtn.className = vspk.ready ? 'p-btn pl-mini-btn' : 'p-btn p-primary pl-mini-btn';
      }}

      const uinputStatusEl = document.getElementById('lh-uinput-status');
      const uinputBadgeEl = document.getElementById('lh-uinput-badge');
      const uinputGuideBtn = document.getElementById('btn-lh-uinput-guide');
      if (uinputStatusEl) {{
        uinputStatusEl.textContent = env.inputDeviceWritable
          ? '/dev/uinput 写权限正常，支持低延迟虚拟键鼠与手柄输入'
          : (env.inputHint || '当前用户暂无 /dev/uinput 写权限，建议加入 input 组并重新登录');
      }}
      if (uinputBadgeEl) {{
        uinputBadgeEl.textContent = env.inputDeviceWritable ? '已就绪' : '需授权';
        uinputBadgeEl.className = 'pl-badge ' + (env.inputDeviceWritable ? 'ok' : '');
      }}
      if (uinputGuideBtn) {{
        uinputGuideBtn.style.display = env.inputDeviceWritable ? 'none' : '';
        uinputGuideBtn.dataset.cmd = env.uinputSetupCommand || 'sudo usermod -aG input $USER';
      }}

      const dispListEl = document.getElementById('lh-displays-list');
      if (dispListEl) {{
        const list = Array.isArray(st.displays) ? st.displays : [];
        if (!list.length) {{
          dispListEl.innerHTML = '<div class="pl-muted">未检测到显示器</div>';
        }} else {{
          dispListEl.innerHTML = list.map(d => `
            <div class="pl-display-pill ${{d.isVirtual ? 'is-virtual' : ''}}">
              <span><strong>${{escapeHtml(d.name || d.connector || 'Display')}}</strong> · ${{Number(d.width) || 0}}×${{Number(d.height) || 0}} @ ${{Number(d.refreshRate) || 60}}Hz</span>
              <span class="pl-badge ${{d.isVirtual ? 'super' : (d.isPrimary ? 'ok' : '')}}">${{d.isVirtual ? '超级屏 · 虚拟屏' : (d.isPrimary ? '主显示器' : '物理屏')}}</span>
            </div>
          `).join('');
        }}
      }}
      const remoteCodeInput = document.getElementById('lh-remote-code');
      if (remoteCodeInput) {{
        const rawCode = String(st.remoteCode || (st.rawStatus && st.rawStatus.remoteCode) || '').replace(/\D+/g, '');
        remoteCodeInput.value = rawCode.length === 9
          ? `${{rawCode.slice(0, 3)}} ${{rawCode.slice(3, 6)}} ${{rawCode.slice(6, 9)}}`
          : rawCode;
      }}
      const tempPwInput = document.getElementById('lh-temp-password');
      if (tempPwInput) {{
        tempPwInput.value = st.tempPassword || (st.rawStatus && st.rawStatus.tempPassword) || '';
      }}
      const rotSel = document.getElementById('lh-temp-pw-rotation');
      const rotMins = document.getElementById('lh-temp-pw-rotation-mins');
      const rotSave = document.getElementById('btn-lh-temp-pw-rotation-save');
      if (rotSel) {{
        const mode = st.tempPasswordRotationMode || (st.rawStatus && st.rawStatus.tempPasswordRotationMode) || 'afterUse';
        rotSel.value = mode;
        const showCustom = mode === 'customMinutes';
        if (rotMins) {{
          rotMins.style.display = showCustom ? '' : 'none';
          if (document.activeElement !== rotMins) {{
            rotMins.value = String(st.tempPasswordRotationMinutes || (st.rawStatus && st.rawStatus.tempPasswordRotationMinutes) || 30);
          }}
        }}
        if (rotSave) rotSave.style.display = showCustom ? '' : 'none';
      }}
      const invInput = document.getElementById('lh-invite-url');
      if (st.inviteStatus && st.inviteStatus.link) {{
        invInput.value = st.inviteStatus.link;
      }} else if (st.inviteStatus && st.inviteStatus.inviteUrl) {{
        invInput.value = st.inviteStatus.inviteUrl;
      }} else if (st.inviteStatus && st.inviteStatus.url) {{
        invInput.value = st.inviteStatus.url;
      }} else {{
        invInput.value = '';
      }}
      syncHomeLocalHostCard(st);
      const appList = document.getElementById('lh-approvals-pending');
      if (appList) {{
        appList.innerHTML = '';
        (st.pendingApprovals || []).forEach(req => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          row.innerHTML = `<span>${{escapeHtml(req.deviceName || 'Client')}} · ${{escapeHtml(req.peerIp || '')}}</span><span class="pl-actions"><button class="p-btn p-primary pl-mini-btn" data-ap-allow="${{escapeHtml(req.id)}}">仅允许本次</button><button class="p-btn pl-mini-btn" data-ap-deny="${{escapeHtml(req.id)}}">拒绝</button></span>`;
          row.querySelector('[data-ap-allow]').addEventListener('click', async () => {{
            try {{
              await api('local-host/approval-decide', {{ id: req.id, decision: 'allowOnce' }});
              toast('Allowed once');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          row.querySelector('[data-ap-deny]').addEventListener('click', async () => {{
            try {{
              await api('local-host/approval-decide', {{ id: req.id, decision: 'deny' }});
              toast('Denied');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          appList.appendChild(row);
        }});
      }}
      const peersList = document.getElementById('lh-peers-list');
      if (peersList) {{
        peersList.innerHTML = '';
        (st.peers || []).forEach(dev => {{
          const row = document.createElement('div');
          row.className = 'pl-row-between pl-list-row';
          const canTrust = !!st.accessPasswordConfigured;
          const label = dev.trusted ? '取消信任' : '设为信任';
          row.innerHTML = `<span>${{escapeHtml(dev.name || 'Device')}} <span class="pl-badge ${{dev.trusted ? 'ok' : ''}}">${{dev.trusted ? 'Trusted' : 'Once'}}</span></span><button class="p-btn pl-mini-btn" ${{!dev.trusted && !canTrust ? 'disabled' : ''}}>${{label}}</button>`;
          row.querySelector('button').addEventListener('click', async () => {{
            try {{
              await api('local-host/peer-trust', {{ fingerprint: dev.fingerprint, trusted: !dev.trusted }});
              toast(dev.trusted ? 'Trust revoked' : 'Device trusted');
              await refreshLocalHost();
            }} catch (e) {{ toast(e.message, true); }}
          }});
          peersList.appendChild(row);
        }});
      }}
      const sshList = document.getElementById('lh-ssh-pending');
      sshList.innerHTML = '';
      (st.sshPending || []).forEach(req => {{
        const row = document.createElement('div');
        row.className = 'pl-row-between pl-list-row';
        row.innerHTML = `<span>${{escapeHtml(req.id || '')}} · ${{escapeHtml(req.fingerprint || '')}}</span><button class="p-btn p-primary pl-mini-btn">Approve</button>`;
        row.querySelector('button').addEventListener('click', async () => {{
          try {{
            await api('local-host/ssh-approve', {{ id: req.id, fingerprint: req.fingerprint }});
            toast('SSH request approved');
            await refreshLocalHost();
          }} catch (e) {{ toast(e.message, true); }}
        }});
        sshList.appendChild(row);
      }});
    }}

    async function refreshSsh() {{
      if (!TOKEN) return;
      const store = await api('ssh/list');
      const list = document.getElementById('ssh-profiles-list');
      const sel = document.getElementById('ssh-active-profile');
      list.innerHTML = '';
      sel.innerHTML = '';
      (store.profiles || []).forEach(p => {{
        const opt = document.createElement('option');
        opt.value = p.id;
        opt.textContent = `${{p.name}} (${{p.username}}@${{p.host}}:${{p.port}})`;
        sel.appendChild(opt);
        const card = document.createElement('div');
        card.className = 'pl-card';
        card.innerHTML = `<div class="pl-row-between"><strong>${{escapeHtml(p.name)}}</strong><button class="p-btn pl-mini-btn" data-del="${{escapeHtml(p.id)}}">Remove</button></div><div class="pl-muted">${{escapeHtml(p.username)}}@${{escapeHtml(p.host)}}:${{Number(p.port) || 22}}</div>`;
        card.querySelector('button').addEventListener('click', async () => {{
          await api('ssh/remove', {{ id: p.id }});
          await refreshSsh();
        }});
        list.appendChild(card);
      }});
    }}

    function formatBytes(n) {{
      const bytes = Number(n) || 0;
      if (bytes < 1024) return bytes + ' B';
      if (bytes < 1024 * 1024) return (bytes / 1024).toFixed(1) + ' KB';
      if (bytes < 1024 * 1024 * 1024) return (bytes / (1024 * 1024)).toFixed(1) + ' MB';
      return (bytes / (1024 * 1024 * 1024)).toFixed(2) + ' GB';
    }}

    function setFileTransferStatus(msg) {{
      const el = document.getElementById('file-transfer-status');
      if (el) el.textContent = msg || '';
    }}

    async function loadRemoteRoots() {{
      if (!TOKEN) return;
      const hostUuid = document.getElementById('file-target-host')?.value || '';
      const rootsWrap = document.getElementById('remote-roots-bar');
      const listWrap = document.getElementById('remote-files-list');
      const pathEl = document.getElementById('remote-current-path');
      if (!hostUuid) {{
        if (rootsWrap) rootsWrap.innerHTML = '';
        if (listWrap) listWrap.innerHTML = '<div class="pl-muted">请先选择目标主机</div>';
        return;
      }}
      setFileTransferStatus(CURRENT_LANG.startsWith('zh') ? '正在读取远端根目录…' : 'Loading remote roots…');
      try {{
        const res = await api('files/roots', {{ hostUuid }});
        const roots = Array.isArray(res.roots) ? res.roots : [];
        if (rootsWrap) {{
          rootsWrap.innerHTML = '';
          roots.forEach(r => {{
            const btn = document.createElement('button');
            btn.type = 'button';
            btn.className = 'p-btn pl-mini-btn';
            btn.textContent = `${{r.label}} (${{r.path}})`;
            btn.addEventListener('click', () => loadRemoteDir(r.path));
            rootsWrap.appendChild(btn);
          }});
        }}
        setFileTransferStatus('');
        if (roots.length > 0) {{
          await loadRemoteDir(roots[0].path);
        }} else if (pathEl) {{
          pathEl.textContent = CURRENT_LANG.startsWith('zh') ? '远端未返回可浏览目录' : 'No remote roots returned';
        }}
      }} catch (e) {{
        setFileTransferStatus('');
        if (listWrap) listWrap.innerHTML = `<div class="pl-muted">${{escapeHtml(e.message)}}</div>`;
        toast(e.message, true);
      }}
    }}

    async function loadRemoteDir(remotePath) {{
      if (!TOKEN || !remotePath) return;
      const hostUuid = document.getElementById('file-target-host')?.value || '';
      const listWrap = document.getElementById('remote-files-list');
      const pathEl = document.getElementById('remote-current-path');
      const upBtn = document.getElementById('btn-remote-up');
      setFileTransferStatus(CURRENT_LANG.startsWith('zh') ? '正在列出远端目录…' : 'Listing remote folder…');
      try {{
        const res = await api('files/list', {{ hostUuid, path: remotePath }});
        REMOTE_BROWSE_PATH = res.path || remotePath;
        REMOTE_PARENT_PATH = res.parent || null;
        if (pathEl) pathEl.textContent = REMOTE_BROWSE_PATH;
        if (upBtn) upBtn.disabled = !REMOTE_PARENT_PATH;
        if (listWrap) {{
          listWrap.innerHTML = '';
          const entries = Array.isArray(res.entries) ? res.entries : [];
          if (!entries.length) {{
            listWrap.innerHTML = '<div class="pl-muted">(空目录)</div>';
          }}
          entries.forEach(ent => {{
            const row = document.createElement('div');
            row.className = 'pl-row-between pl-list-row';
            if (ent.isDir) {{
              row.innerHTML = `<span style="cursor:pointer;font-weight:500;">📁 ${{escapeHtml(ent.name)}}</span><button class="p-btn pl-mini-btn" type="button">${{CURRENT_LANG.startsWith('zh') ? '打开' : 'Open'}}</button>`;
              const openDir = () => loadRemoteDir(ent.path);
              row.querySelector('span').addEventListener('click', openDir);
              row.querySelector('button').addEventListener('click', openDir);
            }} else {{
              row.innerHTML = `<span>📄 ${{escapeHtml(ent.name)}} <span class="pl-muted" style="font-size:12px;">(${{formatBytes(ent.size)}})</span></span><button class="p-btn p-primary pl-mini-btn" type="button">${{CURRENT_LANG.startsWith('zh') ? '下载' : 'Download'}}</button>`;
              const dlBtn = row.querySelector('button');
              dlBtn.addEventListener('click', async () => {{
                dlBtn.disabled = true;
                setFileTransferStatus((CURRENT_LANG.startsWith('zh') ? '正在下载 ' : 'Downloading ') + ent.name + '…');
                try {{
                  const dl = await api('files/download', {{ hostUuid, remotePath: ent.path }});
                  const saved = dl.download ? dl.download.localPath : ent.name;
                  toast((CURRENT_LANG.startsWith('zh') ? '已下载到: ' : 'Downloaded to: ') + saved);
                  await refreshFiles();
                }} catch (e) {{
                  toast(e.message, true);
                }} finally {{
                  dlBtn.disabled = false;
                  setFileTransferStatus('');
                }}
              }});
            }}
            listWrap.appendChild(row);
          }});
        }}
        setFileTransferStatus('');
      }} catch (e) {{
        setFileTransferStatus('');
        toast(e.message, true);
      }}
    }}

    async function refreshFiles() {{
      if (!TOKEN) return;
      const store = await api('files/list');
      const list = document.getElementById('files-queue-list');
      list.innerHTML = '';
      (store.items || []).slice().reverse().forEach(it => {{
        const dirBadge = it.direction === 'receive' ? '⬇ Download' : '⬆ Upload';
        const stateCls = it.state === 'completed' ? 'ok' : (it.state === 'failed' ? 'warn' : '');
        const row = document.createElement('div');
        row.className = 'pl-row-between pl-card';
        row.innerHTML = `<div><strong>${{escapeHtml(it.remoteName)}}</strong> <span class="pl-badge">${{dirBadge}}</span> <span class="pl-badge ${{stateCls}}">${{escapeHtml(it.state)}}</span><div class="pl-muted">${{formatBytes(it.sizeBytes)}} · ${{escapeHtml(it.localPath || '')}}${{it.sha256 ? ' · SHA256: ' + escapeHtml(String(it.sha256).slice(0,12)) + '…' : ''}}${{it.error ? ' · ' + escapeHtml(it.error) : ''}}</div></div><button class="p-btn pl-mini-btn">Cancel</button>`;
        row.querySelector('button').addEventListener('click', async () => {{
          await api('files/cancel', {{ id: it.id }});
          await refreshFiles();
        }});
        list.appendChild(row);
      }});
    }}

    async function refreshRendezvousServers() {{
      if (!TOKEN) return;
      const res = await api('rendezvous-servers');
      const box = document.getElementById('rendezvous-servers-input');
      if (box && Array.isArray(res.servers)) {{
        box.value = res.servers.join('\n');
      }}
    }}

    function syncResPreset(modeOverride) {{
      const resPresetEl = document.getElementById('pref-res-preset');
      const prefWEl = document.getElementById('pref-width');
      const prefHEl = document.getElementById('pref-height');
      if (!resPresetEl || !prefWEl || !prefHEl) return;
      const effectiveMode = modeOverride || (resPresetEl.value === 'match_client' ? 'match_client' : 'fixed');
      if (effectiveMode === 'match_client') {{
        const screen = currentClientScreenSize();
        prefWEl.value = String(screen.width);
        prefHEl.value = String(screen.height);
        prefWEl.disabled = true;
        prefHEl.disabled = true;
        resPresetEl.value = 'match_client';
        return;
      }}
      prefWEl.disabled = false;
      prefHEl.disabled = false;
      const val = `${{Number(prefWEl.value)}}x${{Number(prefHEl.value)}}`;
      const matched = Array.from(resPresetEl.options).some(o => o.value === val);
      resPresetEl.value = matched ? val : 'custom';
    }}

    function syncInStreamControlsFromPrefs(streamPrefs, uiPrefs) {{
      if (uiPrefs) {{
        const ctrlPs = document.getElementById('ctrl-privacy-screen');
        const ctrlLd = document.getElementById('ctrl-lock-disconnect');
        if (ctrlPs && typeof uiPrefs.privacyScreen === 'boolean') ctrlPs.checked = !!uiPrefs.privacyScreen;
        if (ctrlLd && typeof uiPrefs.lockOnDisconnect === 'boolean') ctrlLd.checked = !!uiPrefs.lockOnDisconnect;
      }}
    }}

    async function refreshPrefs() {{
      if (!TOKEN) return;
      await refreshRendezvousServers().catch(() => {{}});
      const p = await api('prefs');
      const resPresetEl = document.getElementById('pref-res-preset');
      const prefWEl = document.getElementById('pref-width');
      const prefHEl = document.getElementById('pref-height');
      const isMatchClient = p.resolutionMode === 'match_client';
      if (isMatchClient) {{
        const screen = currentClientScreenSize();
        prefWEl.value = String(screen.width);
        prefHEl.value = String(screen.height);
        prefWEl.disabled = true;
        prefHEl.disabled = true;
        if (resPresetEl) resPresetEl.value = 'match_client';
      }} else {{
        prefWEl.value = p.width;
        prefHEl.value = p.height;
        prefWEl.disabled = false;
        prefHEl.disabled = false;
        if (resPresetEl) {{
          const val = `${{Number(p.width)}}x${{Number(p.height)}}`;
          const matched = Array.from(resPresetEl.options).some(o => o.value === val);
          resPresetEl.value = matched ? val : 'custom';
        }}
      }}
      document.getElementById('pref-fps').value = p.fps;
      document.getElementById('pref-bitrate').value = p.bitrateKbps;
      document.getElementById('pref-codec').value = p.codec;
      document.getElementById('pref-audio').value = p.audioConfig;
      document.getElementById('pref-pacing').value = p.framePacing;
      document.getElementById('pref-hdr').checked = !!p.hdrEnabled;
      const ui = await api('ui-prefs', {{}}).catch(() => null);
      const cursorScaleEl = document.getElementById('pref-cursor-scale');
      const cursorScaleValEl = document.getElementById('pref-cursor-scale-val');
      const rawCursorScale = Number(
        (p && typeof p.cursorScalePercent === 'number')
          ? p.cursorScalePercent
          : (ui && typeof ui.cursorScalePercent === 'number' ? ui.cursorScalePercent : 100)
      );
      const cursorScale = Number.isFinite(rawCursorScale) ? Math.min(200, Math.max(1, Math.round(rawCursorScale))) : 100;
      if (cursorScaleEl) cursorScaleEl.value = String(cursorScale);
      if (cursorScaleValEl) cursorScaleValEl.textContent = `${{cursorScale}}%`;
      if (ui) {{
        const ss = document.getElementById('pref-smart-super-screen');
        const ps = document.getElementById('pref-privacy-screen');
        const ld = document.getElementById('pref-lock-on-disconnect');
        const sk = document.getElementById('pref-capture-system-keys');
        if (ss) ss.checked = ui.smartSuperScreen !== false;
        if (ps) ps.checked = !!ui.privacyScreen;
        if (ld) ld.checked = !!ui.lockOnDisconnect;
        if (sk) sk.checked = ui.captureSystemKeys !== false;
        const cb = document.getElementById('pref-sync-clipboard');
        if (cb) cb.checked = ui.syncClipboard === true;
      }}
    }}

    async function refreshDiagnostics() {{
      if (!TOKEN) return;
      const d = await api('diagnose');
      document.getElementById('diag-json').textContent = JSON.stringify(d, null, 2);
    }}
"#,
        token_js = token_js,
        smoke_js = smoke_js,
        verify_buttons_js = verify_buttons_js,
        lang_js = lang_js,
        theme_js = theme_js,
        icon_eye_js = icon_eye_js,
        icon_eye_off_js = icon_eye_off_js,
        icon_monitor_js = icon_monitor_js,
    )
}