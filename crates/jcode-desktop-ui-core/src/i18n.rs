//! Interface language selection and the English-keyed translation table.
//!
//! Every translatable string is keyed by its English text, so an untranslated
//! or unwrapped string simply renders in English instead of breaking. The
//! table is a single macro invocation: it generates both the compile-time
//! `match` used by [`tr`] and the `ZH_HANS` slice the tests validate.

use serde::{Deserialize, Serialize};
#[cfg(not(any(test, feature = "test-support")))]
use std::sync::atomic::{AtomicU8, Ordering};

/// Interface language. English is the default; Chinese is opt-in in Settings.
#[derive(Clone, Copy, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    En,
    ZhHans,
}

/// Read `appearance.language` leniently: an unknown or misspelled value falls
/// back to English instead of invalidating the whole config file.
pub fn deserialize_language<'de, D>(deserializer: D) -> Result<Language, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<String>::deserialize(deserializer)?;
    Ok(value
        .as_deref()
        .and_then(Language::from_id)
        .unwrap_or_default())
}

impl Language {
    pub const ALL: [Language; 2] = [Language::En, Language::ZhHans];

    /// Stable identifier used in `config.toml` and settings element ids.
    pub fn id(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::ZhHans => "zh_hans",
        }
    }

    /// The language's own name, never translated: a reader looking for their
    /// own language must be able to recognize it in either interface language.
    pub fn label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::ZhHans => "中文",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id.trim().to_ascii_lowercase().as_str() {
            "en" | "en_us" | "english" => Some(Language::En),
            "zh" | "zh_cn" | "zh-cn" | "zh_hans" | "zh-hans" | "chinese" | "中文" => {
                Some(Language::ZhHans)
            }
            _ => None,
        }
    }
}

#[cfg(not(any(test, feature = "test-support")))]
const UNSET: u8 = u8::MAX;

#[cfg(not(any(test, feature = "test-support")))]
static ACTIVE: AtomicU8 = AtomicU8::new(UNSET);

// UI tests run many windows in one process and assert on English text, so the
// override is per thread there: switching language in one test can never leak
// into another. Production shares one process-wide choice.
#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static ACTIVE: std::cell::Cell<Option<Language>> = const { std::cell::Cell::new(None) };
}

/// The language every view renders in. Until something calls [`set_language`]
/// the persisted `appearance.language` preference decides.
pub fn language() -> Language {
    #[cfg(any(test, feature = "test-support"))]
    {
        ACTIVE
            .with(|cell| cell.get())
            .unwrap_or_else(|| crate::config::get().appearance.language)
    }
    #[cfg(not(any(test, feature = "test-support")))]
    {
        match ACTIVE.load(Ordering::Relaxed) {
            value if value == Language::En as u8 => Language::En,
            value if value == Language::ZhHans as u8 => Language::ZhHans,
            _ => crate::config::get().appearance.language,
        }
    }
}

/// Switch the live interface language. Callers persist the preference and
/// refresh their windows; this only changes what [`tr`] returns.
pub fn set_language(language: Language) {
    #[cfg(any(test, feature = "test-support"))]
    ACTIVE.with(|cell| cell.set(Some(language)));
    #[cfg(not(any(test, feature = "test-support")))]
    ACTIVE.store(language as u8, Ordering::Relaxed);
}

/// Translate an English UI string. Unknown strings fall back to English.
pub fn tr(english: &'static str) -> &'static str {
    match language() {
        Language::En => english,
        Language::ZhHans => zh_hans(english),
    }
}

/// Translate a `{}` template and substitute its arguments in order. Every
/// Chinese template keeps the same placeholder count as its English key, which
/// the tests below enforce.
pub fn tr_fmt(template: &'static str, args: &[&str]) -> String {
    let mut out = tr(template).to_string();
    for arg in args {
        match out.find("{}") {
            Some(at) => out.replace_range(at..at + 2, arg),
            None => break,
        }
    }
    out
}

macro_rules! zh_hans_table {
    ($($en:literal => $zh:literal),* $(,)?) => {
        /// Every translated string, for tests and for tooling.
        pub const ZH_HANS: &[(&str, &str)] = &[$(($en, $zh)),*];

        fn zh_hans(english: &'static str) -> &'static str {
            match english {
                $($en => $zh,)*
                _ => english,
            }
        }
    };
}

zh_hans_table! {
    // Shared words.
    "On" => "开",
    "Off" => "关",
    "Cancel" => "取消",
    "Close" => "关闭",
    "Save" => "保存",
    "Copy" => "复制",
    "Retry" => "重试",
    "Loading…" => "加载中…",

    // Settings.
    "Settings" => "设置",
    "Current window" => "当前窗口",
    "Workspace minimap" => "工作区小地图",
    "Show pressed shortcuts" => "显示按下的快捷键",
    "Workspace layout" => "工作区布局",
    "Folder tabs" => "文件夹标签",
    "Normal" => "普通",
    "Machines and default new-panel location →" => "机器与默认新面板位置 →",
    "Color palettes are in the Theme tab." => "配色方案在“主题”标签页。",
    "Interface language" => "界面语言",
    "Language · all windows" => "语言 · 所有窗口",
    "Could not save language setting: {}" => "无法保存语言设置：{}",

    // Sound settings.
    "Sounds · all windows" => "声音 · 所有窗口",
    "Sound effects" => "音效",
    "Soft cues for messages, attention, errors, finished tasks, and opening or closing panels. Off by default." => "为消息、提醒、错误、任务完成以及开关面板播放轻柔提示音。默认关闭。",
    "Play preview" => "试听",
    "Could not save sound setting: {}" => "无法保存声音设置：{}",

    // Account settings.
    "Show account email in sidebar" => "在侧边栏显示账号邮箱",
    "Jcode account" => "Jcode 账号",
    "Account saved on this computer" => "账号已保存在这台电脑上",
    "Optional · Separate from your AI providers" => "可选 · 与你的 AI 服务商分开",
    "Manage account" => "管理账号",
    "Sign in with email" => "用邮箱登录",
    "Could not save account email setting: {}" => "无法保存账号邮箱设置：{}",

    // Settings navigation and return paths.
    "Back to chat" => "返回对话",
    "files" => "文件",
    "accounts" => "账号",
    "theme" => "主题",
    "settings" => "设置",
    "orchestration" => "编排",
    "email" => "邮件",
    "folder" => "文件夹",
    "No connected accounts" => "没有已连接的账号",

    // Theme tab.
    "Theme" => "主题",
    "Choose a palette. Changes save automatically." => "选择配色方案。更改会自动保存。",

    // Voice settings.
    "Voice input (on-device)" => "语音输入（本机处理）",
    "Local speech-to-text. Audio never leaves this computer. Off by default." => "本机语音转文字。音频不会离开这台电脑。默认关闭。",
    "Downloading…" => "下载中…",
    "Ready" => "已就绪",
    "Download" => "下载",
    "Retry ({})" => "重试（{}）",
    "Working…" => "处理中…",
    "Web content is blocked until you allow it for this applet." => "在允许此小程序之前，网页内容已被阻止。",
    "No change content supplied." => "未提供变更内容。",
    "Long line preview: first 4096 characters. Copy diff retains the full line." => "长行预览：只显示前 4096 个字符。复制差异会保留完整行。",
    "Old" => "旧",
    "New" => "新",
    "No changed lines to preview." => "没有可预览的改动行。",
    "Rendering HTML…" => "正在渲染 HTML…",
    "Fit" => "适应",
    "Video" => "视频",
    "remove ×" => "移除 ×",
    "No models match" => "没有匹配的模型",
    "Appending on a new line" => "追加到新行",
    "Screenshot attached" => "已附加截图",
    "copy" => "复制",
    "Could not open first-run Desktop" => "无法打开首次运行的 Desktop",
    "Return to workspace" => "返回工作区",
    "All" => "全部",
    "Todos" => "待办",
    "↻ refresh" => "↻ 刷新",
    "Background  Alt+B" => "后台  Alt+B",
    "empty file" => "空文件",
    "Unfinished work" => "未完成的工作",
    "Todos left in closed sessions. Open the session from the sidebar to continue." => "已关闭会话中留下的待办。从侧边栏打开该会话来继续。",
    "You are all caught up." => "已全部处理完毕。",
    "No tasks yet. Jcode will populate them as work is planned." => "还没有任务。规划工作时 Jcode 会自动填入。",
    "This applet is no longer running." => "此小程序已不再运行。",
    "Git history wasn’t included in this build." => "此版本未包含 Git 历史。",
    "Changelog" => "更新日志",
    "Switch folder" => "切换文件夹",
    "Change review" => "变更审查",
    "Files" => "文件",
    "Copy diff" => "复制差异",
    "No line content supplied by this tool." => "此工具未提供行内容。",
    "Recorded tool change, not a live working-tree diff." => "记录的工具改动，不是实时的 Git 工作区差异。",
    "Collapse" => "折叠",
    "Open in Gmail" => "在 Gmail 中打开",
    "Inline ×" => "内嵌 ×",
    "No images in this session yet" => "此会话中还没有图片",
    "Images read by the model and your attachments will appear here." => "模型读取的图片和你的附件会显示在这里。",
    "Esc to close" => "Esc 关闭",
    "Close ×" => "关闭 ×",
    "Pinch or Ctrl+scroll to zoom · Drag or scroll to pan · Click image to close" => "双指或 Ctrl+滚轮缩放 · 拖动或滚动平移 · 点击图片关闭",
    "Ctrl+Shift+J to stop" => "Ctrl+Shift+J 停止",
    "No accounts match your search." => "没有符合搜索的账号。",
    "Accounts" => "账号",
    "Connect" => "连接",
    "Test" => "测试",
    "Drag an account here" => "将账号拖到此处",
    "Connect an account" => "连接账号",
    "MCP servers" => "MCP 服务器",
    "Show less" => "收起",
    "Configured, not connected" => "已配置，未连接",
    "Orchestration" => "编排",
    "No todos" => "没有待办",
    "Reset" => "重置",
    "Transcribed" => "已转写",
    "Select a remote provider through the model picker. Local sign-ins are not available on this machine." => "请通过模型选择器选择远程服务商。此机器上无法使用本地登录。",
    "Select provider" => "选择服务商",
    "Queued · sends when connected" => "已排队 · 连接后发送",
    "Queue paused · Resume queue" => "队列已暂停 · 恢复队列",
    "Choose a model" => "选择模型",
    "Connect account" => "连接账号",
    "Refresh choices" => "刷新选项",
    "Swarm graph" => "智能体图谱",
    "Context used   ·   Todos:" => "上下文用量   ·   待办：",
    "Done" => "已完成",
    "In progress" => "进行中",
    "Pending" => "待处理",
    "Arrow: dependency · Dashed: reports to" => "箭头：依赖关系 · 虚线：汇报给",
    "Message" => "消息",
    "Report" => "报告",
    "Larger dots carry more tokens · Hover for details" => "圆点越大表示 token 越多 · 悬停查看详情",
    "You said" => "你说",
    "Independent yes probabilities, not shares of a total." => "各自独立的“是”概率，不是占总量的比例。",
    "Offered conversations (newest first)" => "可选的对话（最新在前）",
    "No existing conversations were offered." => "没有可选的已有对话。",
    "Preview" => "预览",
    "Cannot display this PDF" => "无法显示此 PDF",
    "Rendering PDF page…" => "正在渲染 PDF 页面…",
    "This month" => "本月",
    "Monthly limit" => "每月限额",
    "worktree" => "工作树",
    "Sidebar" => "侧边栏",
    "Scroll to switch" => "滚动切换",
    "Actions · click to open" => "操作 · 点击打开",
    "Branches from HEAD. Uncommitted edits stay put. Enter to create, Esc to cancel." => "从 HEAD 创建分支。未提交的修改会保留。回车创建，Esc 取消。",
    "learn" => "学习",
    "Workspace shortcuts" => "工作区快捷键",
    "Navigate, arrange panels, and adjust your view." => "导航、排列面板并调整你的视图。",
    "Press Super+Enter to start a new session here" => "按 Super+Enter 在此开始新会话",
    "+ new session" => "+ 新会话",
    "Session map · two-finger scroll to pan · pinch open or select a session to return" => "会话地图 · 双指滚动平移 · 双指捏合展开或选择会话返回",
    "This panel runs on a remote machine. Ask Jcode to inspect its files in chat. The local file browser is available on local panels." => "此面板运行在远程机器上。可在对话中让 Jcode 检查它的文件。本地文件浏览器只在本地面板可用。",
    "Close selected" => "关闭所选",
    "chat" => "对话",
    "No usage recorded yet" => "还没有用量记录",
    "Your workspace fluency" => "你的工作区熟练度",
    "Super+/ or F1 to close" => "Super+/ 或 F1 关闭",
    "learn next" => "学习下一步",
    "F2 rename session · Composer: ↑/↓ history · Ctrl+K/J prompts · Ctrl+W word delete · Alt+B/F word move · Ctrl+U delete to start · Ctrl/Cmd+Z undo · Esc clear" => "F2 重命名会话 · 输入框：↑/↓ 历史 · Ctrl+K/J 提示 · Ctrl+W 删词 · Alt+B/F 移动词 · Ctrl+U 删到开头 · Ctrl/Cmd+Z 撤销 · Esc 清空",
    "Ask Jcode about the app" => "向 Jcode 询问此应用",
    "Opens a new session with the hints and bundled docs loaded into context." => "打开一个新会话，并把提示和内置文档载入上下文。",
    "No drives were found. Type a folder path instead." => "没有找到磁盘驱动器。请输入文件夹路径。",
    "select" => "选择",
    "cancel" => "取消",
    "⌂  home" => "⌂  主目录",
    "▣  computer" => "▣  此电脑",
    "Applets" => "小程序",
    "Revoke" => "撤销",
    "Jcode Desktop is in beta testing" => "Jcode Desktop 正在测试阶段",
    "Expect bugs. Please report anything that goes wrong." => "可能存在缺陷。如遇异常请反馈。",
    "Jcode Cloud" => "Jcode 云",
    "Retry connection" => "重试连接",
    "Use this computer" => "使用这台电脑",
    "Connection needs attention" => "连接需要处理",
    "Remote sessions start in the remote home. Custom remote directories are not configurable yet." => "远程会话从远程主目录开始。暂时无法自定义远程目录。",
    "New session destination" => "新会话位置",
    "close" => "关闭",
    "Choose where new sessions start. Changing the default leaves existing sessions alone." => "选择新会话的起始位置。更改默认值不会影响已有会话。",
    "Retry startup on default machine" => "在默认机器上重试启动",
    "Connect another machine" => "连接另一台机器",
    "Connect via SSH" => "通过 SSH 连接",
    "Add SSH host…" => "添加 SSH 主机…",
    "Uses your SSH config and keys. First connect in a terminal to trust the host and set up key access. Jcode must be installed on the remote machine." => "使用你的 SSH 配置和密钥。请先在终端连接一次以信任主机并配置密钥访问。远程机器上需要安装 Jcode。",
    "Remote panels start in the remote home. Folder browsing and terminal panels stay local." => "远程面板从远程主目录开始。文件夹浏览和终端面板仍在本地。",
    "Rename session" => "重命名会话",
    "Enter to save · Esc to cancel · F2 to rename" => "回车保存 · Esc 取消 · F2 重命名",
    "Select a session to see its details." => "选择一个会话以查看详情。",
    "Resume session" => "恢复会话",
    "Back · Esc" => "返回 · Esc",
    "‹ Back to chat" => "‹ 返回对话",
    "This spends one reset and cannot be undone. It does not buy credits or raise your plan limits." => "这会消耗一次重置且无法撤销。它不会购买额度或提高套餐上限。",
    "Find bugs in this repo" => "在这个仓库里找 bug",
    "Explain how this codebase is structured" => "解释这个代码库的结构",
    "Write tests for the most fragile code" => "为最脆弱的代码写测试",
    "Fix the failing tests" => "修复失败的测试",
    "Review my uncommitted changes" => "审查我未提交的改动",
    "Refactor the messiest file here" => "重构这里最乱的文件",
    "Document the public API" => "为公共 API 写文档",
    "Speed up the slowest part of this app" => "优化这个应用最慢的部分",
    "Find dead code and remove it" => "找出死代码并删除",
    "Make the error messages clearer" => "让错误信息更清晰",
    "Summarize what changed this week" => "总结这周改了什么",
    "Commit and push my changes" => "提交并推送我的改动",
    "new chat" => "新对话",
    "todos" => "待办",
    "todoist" => "Todoist",
    "Jcode Cloud requires an active paid Jcode subscription." => "Jcode 云需要有效的付费 Jcode 订阅。",
    "Creating your Jcode Cloud machine…" => "正在创建你的 Jcode 云机器…",
    "Installing Jcode on your cloud machine…" => "正在云机器上安装 Jcode…",
    "{} Your queued prompts are preserved." => "{} 你排队的提示词会保留。",
    "Reconnecting to {}… Your queued prompts are preserved." => "正在重新连接 {}… 你排队的提示词会保留。",
    "Session creation failed: invalid saved remote destination. No local session was opened." => "会话创建失败：已保存的远程目标无效。未打开本地会话。",
    "enter a directory path, then press enter to set default" => "输入目录路径后回车设为默认",
    "type a folder name, or a path then enter to go there" => "输入文件夹名或路径后回车前往",
    "Session creation failed · draft retained" => "会话创建失败 · 草稿已保留",
    "No drive matches ‘{}’. Choose a drive from the list." => "没有匹配的磁盘“{}”。请从列表中选择磁盘。",
    "No folder is selected." => "未选择文件夹。",
    "No folder matches ‘{}’. Check the name or enter a full path." => "没有匹配的文件夹“{}”。请检查名称或输入完整路径。",
    "Choose a drive or folder first." => "请先选择磁盘或文件夹。",
    "{} selected" => "已选择 {}",
    "1 swarm agent in this checkout" => "此检出中有 1 个 swarm 智能体",
    "{} swarm agents in this checkout" => "此检出中有 {} 个 swarm 智能体",
    "{}, {} working" => "{}，{} 个正在工作",
    "Unpin session" => "取消固定会话",
    "Pin session" => "固定会话",
    "Remove session from sidebar (transcript stays on disk)" => "从侧边栏移除会话（对话记录保留在磁盘上）",
    "no previous sessions" => "没有历史会话",
    "loading sessions..." => "正在加载会话…",
    "Not connected" => "未连接",
    "Review a banked usage reset. Nothing is spent until you confirm." => "查看已存储的用量重置。确认前不会消耗任何内容。",
    "Opens Jcode pricing in your browser. Nothing is purchased here." => "在浏览器中打开 Jcode 定价页。此处不会购买任何东西。",
    "today {} · total {}" => "今日 {} · 总计 {}",
    "{}% learned" => "已掌握 {}%",
    "{} keystrokes saved" => "节省 {} 次按键",
    "{} spent the long way" => "{} 次走了远路",
    "current default" => "当前默认",
    "Default directory" => "默认目录",
    "switch folder" => "切换文件夹",
    "open folder" => "打开文件夹",
    "Choose a drive or folder to set as the default directory." => "选择磁盘或文件夹作为默认目录。",
    "Choose a drive, click folders to browse, then select the project folder." => "选择磁盘，点击文件夹浏览，然后选择项目文件夹。",
    "Could not find your home folder." => "找不到你的主目录。",
    "Set as default" => "设为默认",
    "open this folder" => "打开此文件夹",
    "Jump to either end" => "跳到任一端",
    "Skip the extra steps. Go straight to the first or last panel." => "跳过中间步骤，直接跳到第一个或最后一个面板。",
    "Workspace {} is empty" => "工作区 {} 是空的",
    "Cannot open {}: {}" => "无法打开 {}：{}",
    "That is a file, not a folder: {}" => "这是文件而不是文件夹：{}",
    "Folder not found: {}" => "找不到文件夹：{}",
    "could not open {}: {}" => "无法打开 {}：{}",
    "contains file · {}" => "含文件 · {}",
    "frequent · {} sessions" => "常用 · {} 个会话",
    "~ (home)" => "~（主目录）",
    "{}s ago" => "{} 秒前",
    "{}m ago" => "{} 分钟前",
    "{}h ago" => "{} 小时前",
    "{}d ago" => "{} 天前",
    "{}w ago" => "{} 周前",
    "{}mo ago" => "{} 个月前",
    "`{}` is a Jcode command, but its {} behavior is not available in Desktop yet." => "`{}` 是 Jcode 命令，但它的 {} 功能在桌面版中还不可用。",
    "Unknown command: `{}`. Type `/help` for available commands." => "未知命令：`{}`。输入 `/help` 查看可用命令。",
    "Image provided to model" => "已向模型提供图片",
    "file is too large to preview ({} bytes)" => "文件太大，无法预览（{} 字节）",
    "binary files cannot be previewed" => "无法预览二进制文件",
    "add a task, for example: Review PR tomorrow" => "添加任务，例如：明天审查 PR",
    "Loading Todoist…" => "正在加载 Todoist…",
    "No open tasks in this view." => "此视图中没有未完成的任务。",
    "{}\n\nSet TODOIST_API_TOKEN, then refresh. The token is never written to Jcode config." => "{}\n\n请设置 TODOIST_API_TOKEN 后刷新。该令牌不会写入 Jcode 配置。",
    "{} open · synced with Todoist" => "{} 个未完成 · 已与 Todoist 同步",
    "unfinished work" => "未完成的工作",
    "Starting session · you can type now" => "正在启动会话 · 现在可以输入",
    "Stopped the active workflow. Queued prompts are preserved and paused, and no continuation was submitted." => "已停止当前工作流。排队的提示词已保留并暂停，且未提交后续内容。",
    "Session workflow status: {}. Use `{}` to continue existing work." => "会话工作流状态：{}。使用 `{}` 继续现有工作。",
    "Switching model to `{}`…" => "正在切换到模型 `{}`…",
    "Reasoning effort set to `{}`." => "推理强度已设为 `{}`。",
    "Session renamed." => "会话已重命名。",
    "Rewind undone." => "已撤销回退。",
    "Rewind numbering starts at 1." => "回退编号从 1 开始。",
    "Rewound to message {}." => "已回退到第 {} 条消息。",
    "Usage: `/rewind <message number|undo>`." => "用法：`/rewind <消息编号|undo>`。",
    "Use `/rewind <message number>` to rewind, or `/rewind undo` to restore." => "使用 `/rewind <消息编号>` 回退，或用 `/rewind undo` 恢复。",
    "Conversation history cleared." => "对话历史已清空。",
    "Context compacted." => "上下文已压缩。",
    "Checking for pi-gui updates…" => "正在检查 pi-gui 更新…",
    "pi-gui is already checking for updates." => "pi-gui 已在检查更新。",
    "A pi-gui update is downloading in the background." => "pi-gui 更新正在后台下载。",
    "Installing the update and restarting pi-gui…" => "正在安装更新并重启 pi-gui…",
    "Automatic updates are unavailable in this build of pi-gui." => "此版本的 pi-gui 不支持自动更新。",
    "pi-gui {} is installed. Run `/update` again or click the update chip to restart into it now, or it starts the next time you open pi-gui." => "pi-gui {} 已安装。再次运行 `/update` 或点击更新提示即可立即重启进入新版本，否则会在下次打开 pi-gui 时生效。",
    " or {}" => " 或 {}",
    "Reasoning effort is not available for this model." => "此模型不支持推理强度设置。",
    "Effort: `{}`. Use `/effort <{}>`{} to change it." => "推理强度：`{}`。使用 `/effort <{}>`{} 修改。",
    "Failed to save session: {}" => "保存会话失败：{}",
    "Failed to unsave session: {}" => "取消保存会话失败：{}",
    "📌 Session saved as \"{}\". It will appear at the top of /resume." => "📌 会话已保存为“{}”。它会出现在 /resume 顶部。",
    "📌 Session saved. It will appear at the top of /resume." => "📌 会话已保存。它会出现在 /resume 顶部。",
    "Session removed from saved." => "会话已从保存列表中移除。",
    "Requested the session change. The conversation will refresh after the runtime confirms it." => "已请求会话变更。运行时确认后会刷新对话。",
    "Running tools" => "正在运行工具",
    "Compacting context" => "正在压缩上下文",
    "Error details hidden" => "错误详情已隐藏",
    "Background task" => "后台任务",
    "Cache miss" => "缓存未命中",
    "Video attachment · {}" => "视频附件 · {}",
    "Image attachment" => "图片附件",
    "{} (could not display {})" => "{}（无法显示 {}）",
    "{} · {}" => "{} · {}",
    "Waiting to reconnect to this session…" => "正在等待重新连接此会话…",
    "What would you like to work on?" => "你想做什么？",
    "SSH · {}" => "SSH · {}",
    "Running on {} · {}" => "运行于 {} · {}",
    "Running on {}" => "运行于 {}",
    "finished" => "已完成",
    "running" => "运行中",
    "1 subagent in this checkout" => "此检出中有 1 个子代理",
    "{} subagents in this checkout" => "此检出中有 {} 个子代理",
    "{} working" => "{} 个正在工作",
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_is_the_default_and_returns_the_key_unchanged() {
        assert_eq!(Language::default(), Language::En);
        assert_eq!(Language::from_id("zh"), Some(Language::ZhHans));
        assert_eq!(Language::from_id("EN"), Some(Language::En));
        assert_eq!(Language::from_id("klingon"), None);
        assert_eq!(Language::ZhHans.label(), "中文");
        assert_eq!(Language::En.label(), "English");
    }

    #[test]
    fn chinese_translates_known_keys_and_keeps_unknown_ones() {
        set_language(Language::ZhHans);
        assert_eq!(tr("Settings"), "设置");
        assert_eq!(tr("On"), "开");
        assert_eq!(tr("this string has no translation"), "this string has no translation");
        set_language(Language::En);
        assert_eq!(tr("Settings"), "Settings");
    }

    #[test]
    fn templates_keep_their_placeholder_count() {
        for (english, chinese) in ZH_HANS {
            assert_eq!(
                english.matches("{}").count(),
                chinese.matches("{}").count(),
                "placeholder count differs for {english:?}"
            );
            assert!(!chinese.is_empty(), "empty translation for {english:?}");
            assert_ne!(english, chinese, "untranslated entry {english:?}");
        }
    }

    #[test]
    fn every_key_is_unique() {
        let mut keys: Vec<&str> = ZH_HANS.iter().map(|(english, _)| *english).collect();
        keys.sort_unstable();
        let before = keys.len();
        keys.dedup();
        assert_eq!(before, keys.len(), "duplicate translation key");
    }

    #[test]
    fn tr_fmt_substitutes_arguments_in_order() {
        set_language(Language::ZhHans);
        assert_eq!(
            tr_fmt("Could not save language setting: {}", &["denied"]),
            "无法保存语言设置：denied"
        );
        set_language(Language::En);
        assert_eq!(
            tr_fmt("Could not save language setting: {}", &["denied"]),
            "Could not save language setting: denied"
        );
    }
}
