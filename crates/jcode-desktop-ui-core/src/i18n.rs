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

/// Translate a string that is built at runtime rather than written in the UI.
/// Unknown strings fall back to English.
pub fn tr_dyn(text: &str) -> &str {
    match language() {
        Language::En => text,
        Language::ZhHans => ZH_HANS
            .iter()
            .find(|(english, _)| *english == text)
            .map(|(_, chinese)| *chinese)
            .unwrap_or(text),
    }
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

    // Agent settings.
    "Agents" => "智能体",
    "Built-in subagents" => "内置子代理",
    "Subagents run as real child pi sessions under the parent session." => "子代理作为真实子 pi 会话运行在父会话下。",
    "Swarm mode" => "集群模式",
    "Swarm starts several subagents in parallel under the parent session." => "集群模式在父会话下并行启动多个子代理。",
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
    "Waiting to reconnect to this session…" => "正在等待重新连接此会话…",
    "What would you like to work on?" => "你想做什么？",
    "SSH · {}" => "SSH 连接 · {}",
    "Running on {} · {}" => "运行于 {} · {}",
    "Running on {}" => "运行于 {}",
    "finished" => "已完成",
    "running" => "运行中",
    "1 subagent in this checkout" => "此检出中有 1 个子代理",
    "{} subagents in this checkout" => "此检出中有 {} 个子代理",
    "{} working" => "{} 个正在工作",

    // Shortcut coach and showcase.
    "or" => "或",
    "then" => "然后",
    "Switch panels" => "切换面板",
    "Switch strips" => "切换面板组",
    "Jump to ends" => "跳到两端",
    "Previous panel" => "上一个面板",
    "Overview" => "总览",
    "Reorder panel" => "调整面板顺序",
    "Move to strip" => "移到面板组",
    "Move to end" => "移到末端",
    "Resize panel" => "调整面板宽度",
    "Fill / restore" => "填满 / 还原",
    "Panel width" => "面板宽度",
    "New session" => "新建会话",
    "Close panel" => "关闭面板",
    "Shortcut" => "快捷键",
    "focus the panel left or right" => "向左或向右切换面板",
    "move between strips" => "在面板组之间移动",
    "jump to the first or last panel" => "跳到第一个或最后一个面板",
    "flip back to the panel you came from" => "回到刚才的面板",
    "see every session at once" => "同时查看所有会话",
    "reorder the focused panel" => "重新排列当前面板",
    "send the panel to another strip" => "把面板移到另一个面板组",
    "send the panel to the far end" => "把面板移到最末端",
    "cycle the panel width preset" => "循环切换面板宽度预设",
    "fill the window, then restore" => "填满窗口，然后还原",
    "set an exact panel width" => "设置精确的面板宽度",
    "open a session right of this one" => "在右侧打开新会话",
    "close the focused panel" => "关闭当前面板",
    "instead of clicking a panel to focus it" => "而不必点击面板来聚焦",
    "instead of hunting for the strip in the overview" => "而不必在总览里寻找面板组",
    "instead of pressing super-h or super-l repeatedly" => "而不必反复按 super-h 或 super-l",
    "instead of navigating back by hand" => "而不必手动返回",
    "instead of walking the strips to find a session" => "而不必逐个面板组查找会话",
    "instead of leaving panels where they landed" => "而不必让面板停在原地",
    "instead of keeping unrelated work on one strip" => "而不必把无关工作挤在同一个面板组",
    "instead of pressing super-shift-l repeatedly" => "而不必反复按 super-shift-l",
    "instead of reaching for a specific width key" => "而不必去找特定的宽度按键",
    "instead of setting 100% and sizing back by hand" => "而不必先设成 100% 再手动缩回",
    "instead of cycling past the width you wanted" => "而不必循环到想要的宽度之后",
    "instead of clicking the new session card" => "而不必点击新建会话卡片",
    "instead of leaving finished sessions open" => "而不必把已完成的会话一直开着",

    // Voice input.
    "Added to draft" => "已添加到草稿",
    "Connecting…" => "正在连接…",
    "Listening" => "正在聆听",
    "Listening…" => "正在聆听…",
    "Transcribing…" => "正在转写…",
    "Jev is choosing…" => "Jev 正在选择…",
    "Jev routing…" => "Jev 正在路由…",
    "Microphone access is disabled in offline previews." => "离线预览中已禁用麦克风。",
    "No speech was detected. Try recording again." => "未检测到语音，请再试一次。",
    "Queued until connected" => "已排队，等待连接",
    "Sent to agent" => "已发送给代理",
    "Start voice" => "开始语音",
    "Cancel microphone connection" => "取消麦克风连接",
    "Stop voice" => "停止语音",
    "Cancel voice request" => "取消语音请求",
    "Jev chose: Quick action · Navigation unavailable. Transcript kept in the draft." => "Jev 选择：快捷操作 · 导航不可用。转写内容已保留在草稿中。",
    "Jev could not match a session in your last 20. Transcript kept in the draft." => "Jev 无法在你最近 20 个会话中匹配到会话。转写内容已保留在草稿中。",
    "Jev routing unavailable: {}. Transcript kept in the draft." => "Jev 路由不可用：{}。转写内容已保留在草稿中。",
    "Jev chose: Coding agent · Queued until connected" => "Jev 选择：编码代理 · 已排队，等待连接",
    "Jev chose: Coding agent · Sent now" => "Jev 选择：编码代理 · 已立即发送",
    "Jev chose: Quick action · Navigation" => "Jev 选择：快捷操作 · 导航",
    "Jev chose: Quick action · Open session" => "Jev 选择：快捷操作 · 打开会话",

    // Error recovery.
    "Resume" => "继续",
    "Choose model" => "选择模型",
    "Log in" => "登录",
    "{} is unavailable. Switching to {} would resend about {} input tokens (~{} characters). Choose model to review and confirm a route. No model has been switched." => "{} 当前不可用。切换到 {} 会重新发送约 {} 个输入 token（约 {} 个字符）。请通过“选择模型”查看并确认路线。当前没有切换任何模型。",
    "The provider couldn't verify model access. Your model hasn't changed. Try again shortly." => "提供方无法验证模型访问权限。你的模型没有变化，请稍后重试。",
    "Account authentication failed. Log in again or choose another model." => "账号认证失败。请重新登录或选择其他模型。",
    "This model is unavailable for the current account. Choose another model." => "当前账号无法使用此模型。请选择其他模型。",
    "The provider's usage or rate limit was reached. Choose another model or log in to a different account." => "已达到提供方的用量或速率限制。请选择其他模型，或登录其他账号。",

    // Desktop slash commands.
    "recording" => "录制中",
    "stopped" => "已停止",
    "Git diff" => "Git 差异",
    "Git status" => "Git 状态",
    "Session transcript" => "会话记录",
    "Desktop log" => "桌面日志",
    "Desktop configuration" => "桌面配置",
    "{}: `{}`. Use `{} <{}>` to change it." => "{}：`{}`。用 `{} <{}>` 修改。",
    "{} Usage: `{} <{}>`." => "{} 用法：`{} <{}>`。",
    "pi-gui {}\n\nRevision: `{}`\n\n{}\n\nPlatform: `{}/{}`" => "pi-gui {}\n\n修订：`{}`\n\n{}\n\n平台：`{}/{}`",
    "Usage: `{}{}`." => "用法：`{}{}`。",
    "{} cannot inspect the remote checkout from this Desktop. Open the session's remote terminal to run `git {}` there." => "{} 无法从本桌面检查远程检出。请打开该会话的远程终端，在那里运行 `git {}`。",
    "Reading {} in `{}`…" => "正在读取 {}（目录 `{}`）…",
    "This session has no working directory to inspect." => "此会话没有可检查的工作目录。",
    "The session transcript lives on the remote host, not this Desktop. Use the remote terminal to access its Jcode sessions directory." => "会话记录保存在远程主机上，而不在本桌面。请使用远程终端访问其 Jcode 会话目录。",
    "Could not locate the Jcode sessions directory." => "找不到 Jcode 会话目录。",
    "The session has not received a persisted session ID yet." => "此会话还没有获得已持久化的会话 ID。",
    "Desktop configuration: `{}`\n\n```toml\n{}\n```\n\nUse `/config open` to edit the file. Display commands apply live. Startup-only settings need a Desktop restart." => "桌面配置：`{}`\n\n```toml\n{}\n```\n\n用 `/config open` 编辑该文件。显示类命令会立即生效，仅启动时读取的设置需要重启桌面。",
    "Marked the current location in the Desktop log. Marker: `{}`. Log: `{}`. Use `/log open` to open it." => "已在桌面日志中标记当前位置。标记：`{}`。日志：`{}`。用 `/log open` 打开它。",
    "## Desktop keybindings\n\nRegistered bindings in declaration order. Context determines availability, and later bindings take precedence. `/keys refresh` reads this live keymap again. Desktop uses GPUI rather than terminal key protocols. OS-reserved shortcuts may intercept a binding and are not detectable from this keymap.\n\n{}" => "## 桌面快捷键\n\n以下为按声明顺序注册的绑定。上下文决定其可用性，靠后的绑定优先。`/keys refresh` 会重新读取当前键位表。桌面使用 GPUI 而非终端按键协议。系统保留的快捷键可能会拦截某些绑定，且无法从该键位表检测到。\n\n{}",
    "Current Desktop theme: `{}`.\n\nUse `/colors <theme-id>` to apply and save a theme.\n\n{}" => "当前桌面主题：`{}`。\n\n用 `/colors <主题 id>` 应用并保存主题。\n\n{}",
    "Desktop theme set to **{}**." => "桌面主题已设为 **{}**。",
    "Could not save theme: {}" => "无法保存主题：{}",
    "Unknown Desktop theme. Use `/colors list` to see exact theme IDs." => "未知的桌面主题。用 `/colors list` 查看确切的主题 id。",
    "Desktop uses its built-in Handterm terminal engine, so terminal escape-sequence setup for the TUI is unnecessary. Open a terminal panel using Desktop's terminal shortcut. Scrollback is configured with `terminal.scrollback_lines` in `/config`. No shell configuration was changed." => "桌面使用内置的 Handterm 终端引擎，因此不需要为 TUI 配置终端转义序列。用桌面的终端快捷键打开终端面板。回滚行数通过 `/config` 中的 `terminal.scrollback_lines` 配置。没有修改任何 shell 配置。",
    "Unexpected arguments for `{}`." => "`{}` 的参数无效。",
    "Desktop debug-demo recording: `{}`. This records JSON state, not video or audio. Use `/record start` or `/record stop`." => "桌面调试演示录制：`{}`。它记录 JSON 状态，而不是视频或音频。用 `/record start` 或 `/record stop`。",
    "Stopping debug-demo recording and flushing its JSONL file." => "正在停止调试演示录制并写入其 JSONL 文件。",
    "No debug-demo recording is running in this panel." => "此面板中没有正在运行的调试演示录制。",
    "Usage: `/record [start|stop|status]`. Records a bounded JSON debug-state timeline, not video." => "用法：`/record [start|stop|status]`。它记录有长度限制的 JSON 调试状态时间线，而不是视频。",
    "A debug-demo recording is already running in this panel. Use `/record stop`." => "此面板中已有调试演示录制在运行。用 `/record stop` 停止。",
    "Recording a Desktop debug-state demo to `{}`. This is JSONL, not video or audio, and includes transcript and draft content. Automatically stops after 60 seconds or 8 MiB. Use `/record stop`, and review the file before sharing." => "正在把桌面调试状态演示录制到 `{}`。这是 JSONL，不是视频或音频，且包含对话记录与草稿内容。60 秒或 8 MiB 后会自动停止。可用 `/record stop` 停止，分享前请先检查文件。",
    "Saved debug-demo recording: `{}` ({} snapshots, {} bytes). This is JSONL debug state, not a screen recording." => "已保存调试演示录制：`{}`（{} 个快照，{} 字节）。这是 JSONL 调试状态，而不是屏幕录像。",
    "Debug-demo recording failed: {}. Partial file: `{}`." => "调试演示录制失败：{}。部分文件：`{}`。",
    "Cannot resolve capture path: {}" => "无法解析捕获路径：{}",
    "Captured Desktop debug state: `{}`. This is a JSON snapshot, not a screen image. It contains the current session transcript and draft, so review it before sharing." => "已捕获桌面调试状态：`{}`。这是 JSON 快照，而不是屏幕图像。它包含当前会话的对话记录与草稿，分享前请先检查。",
    "Could not capture Desktop debug state: {}" => "无法捕获桌面调试状态：{}",
    "{} is not a file: `{}`." => "{} 不是文件：`{}`。",
    "Could not open {}: `{}` ({})." => "无法打开 {}：`{}`（{}）。",
    "Requested opening {}: `{}`." => "已请求打开 {}：`{}`。",
    "`{}`: {}. Existing files are never overwritten." => "`{}`：{}。已存在的文件永远不会被覆盖。",
    "Could not run git: {}" => "无法运行 git：{}",
    "Git failed: {}" => "Git 执行失败：{}",
    "No tracked-file changes in this diff. Untracked files appear in `/git`." => "此差异中没有已跟踪文件的改动。未跟踪的文件会在 `/git` 中显示。",
    "Working tree is clean." => "工作区是干净的。",
    "Output truncated to 64,000 characters." => "输出已截断到 64,000 个字符。",

    // Account onboarding.
    "Sending code…" => "正在发送验证码…",
    "Verify" => "验证",
    "Verifying…" => "正在验证…",
    "Signed in" => "已登录",
    "Import" => "导入",
    "Skip" => "跳过",
    "Open Gmail" => "打开 Gmail",
    "Sending…" => "正在发送…",
    "Send code" => "发送验证码",
    "None yet" => "还没有",
    "In Jcode" => "Jcode 中已有",
    "Can import" => "可导入",
    "AI provider logins" => "AI 提供方登录",
    "Welcome to Jcode" => "欢迎使用 Jcode",
    "Check your email" => "请查看邮箱",
    "You're signed in" => "你已登录",
    "Signed in to Jcode" => "已登录 Jcode",
    "Use another email" => "换一个邮箱",
    "Finish onboarding" => "完成引导",
    "Hide themes" => "隐藏主题",
    "Theme: {}" => "主题：{}",
    "from {}" => "来自 {}",
    "Signed in as {}" => "已登录为 {}",
    "We emailed a code to {}" => "我们已把验证码发送到 {}",
    "Could not start sign-in. Please try again." => "无法开始登录，请重试。",
    "Could not save the welcome preference. Sign-in may be offered next launch." => "无法保存欢迎偏好设置。下次启动时可能会再次提示登录。",
    "6-digit code" => "6 位验证码",
    "Enter the 6-digit code from the email." => "请输入邮件中的 6 位验证码。",
    "Enter your email to sign in." => "请输入邮箱地址以登录。",
    "Enter a valid email address." => "请输入有效的邮箱地址。",
    "That code is not right." => "验证码不正确。",
    "That code is not right. 1 try left." => "验证码不正确，还可以再试 1 次。",
    "That code is not right. {} tries left." => "验证码不正确，还可以再试 {} 次。",
    "That code expired. Send a new one, or skip for now." => "验证码已过期。请重新发送，或暂时跳过。",
    "Signed in, but the welcome preference could not be saved." => "已登录，但无法保存欢迎偏好设置。",
    "Optional. Sign in to sync sessions and settings." => "可选。登录后可同步会话与设置。",
    "Found in your coding agent logins. Pick one and we'll email it a code." => "在你的编码代理登录信息中找到了这些邮箱。选择一个，我们会发送验证码。",
    "Looking in other tools…" => "正在查找其他工具…",
    "Nothing found in other tools" => "在其他工具中没有找到",
    "Nothing new. Jcode already has these." => "没有新内容，Jcode 中已有这些登录。",
    "Rehearsal: would import 1 login" => "演练：将导入 1 个登录",
    "Rehearsal: would import {} logins" => "演练：将导入 {} 个登录",
    "Imported 1 login" => "已导入 1 个登录",
    "Imported {} logins" => "已导入 {} 个登录",
    "Imported {} of {} logins. Check Accounts for details." => "已导入 {} / {} 个登录，详情请查看账号。",
    "Could not import logins: {}" => "无法导入登录：{}",

    // Login accounts.
    "{} (est.)" => "{}（估算）",
    "Default" => "默认",
    "In use" => "使用中",
    "Auto-switch" => "自动切换",
    "Manual" => "手动",
    "Resets not eligible" => "不符合重置条件",
    "Reset availability unavailable" => "无法获取重置可用性",
    "1 reset banked" => "已存 1 次重置",
    "{} resets banked" => "已存 {} 次重置",
    "Session reset ready" => "会话重置已就绪",
    "0 banked resets · next in {}" => "已存 0 次重置 · 下次在 {} 后",
    "0 banked resets" => "已存 0 次重置",
    "Drag to reorder or move between Auto-switch and Manual" => "拖动可重新排序，或在“自动切换”与“手动”之间移动",
    "Move up in auto-switch order" => "在自动切换顺序中上移",
    "Move down in auto-switch order" => "在自动切换顺序中下移",
    "Send one small live request through this account to confirm it works. Uses a little quota or credit." => "通过此账号发送一次小的实时请求来确认它可用。会消耗少量额度或余额。",
    "The first account is the default for new sessions. The rest take over in order when one runs out or fails. Drag the ≡ handle or use ↑ ↓ to reorder." => "第一个账号是新会话的默认账号。其余账号会在前面的账号用完或失败时按顺序接管。拖动 ≡ 手柄或使用 ↑ ↓ 来重新排序。",
    "Never switched to automatically. Used only when you pick it." => "不会被自动切换使用，只有你手动选择时才会用到。",
    "+ Another {} account" => "+ 另一个 {} 账号",
    "Could not start a network request. Please try again." => "无法发起网络请求，请重试。",
    "You are signed out. Sign in to manage your account." => "你已退出登录，登录后才能管理账户。",
    "Your Jcode sign-in has expired." => "你的 Jcode 登录已过期。",
    "Could not reach Jcode. Check your connection." => "无法连接 Jcode，请检查网络。",
    "No billing is set up yet. Choose a plan first." => "尚未设置付费方式，请先选择一个套餐。",
    "That limit is not allowed." => "该上限不可用。",
    "You already have a plan. Pick a new one to switch." => "你已有套餐，选择新套餐即可切换。",
    "Choose a plan to subscribe first." => "请先选择要订阅的套餐。",
    "Finish the ${}/month plan in your browser. This updates by itself." => "请在浏览器中完成 ${}/月 套餐的支付，完成后此处会自动更新。",
    "{} of {} limit" => "{} / {} 上限",
    "{} used" => "已用 {}",
    "Resets {} · {} credit left" => "{} 重置 · 剩余 {} 额度",
    "Resets {}" => "{} 重置",
    "${}/month plan" => "${}/月 套餐",
    "{} plan" => "{} 套餐",
    "No plan yet" => "尚无套餐",
    "Monthly limit set to ${}" => "月度上限已设为 ${}",
    "Switched to ${}/month" => "已切换到 ${}/月",
    " from your next bill" => "，从下一个账单开始",
    "Switched to ${}/month{}" => "已切换到 ${}/月{}",
    "You're on the ${}/month plan" => "你当前使用 ${}/月 套餐",
    "Checkout not finished yet. Tap a plan to try again." => "支付尚未完成，再次点击套餐重试。",
    "Billing opened in your browser" => "已在浏览器中打开账单页面",
    "Signed out on this computer. The key could not be revoked online." => "已在本机退出登录，但密钥未能在线吊销。",
    "Signed out of Jcode" => "已退出 Jcode",
    "Could not sign out: {}" => "退出登录失败：{}",
    "Loading account…" => "正在加载账户…",
    "Account details unavailable" => "账户信息不可用",
    "Plan · per month" => "套餐 · 每月",
    "Upgrade · per month" => "升级 · 每月",
    "Tap ${} again to switch. Your card on file is used from the next bill." => "再次点击 ${} 即可切换，将从下一个账单起使用已绑定的卡。",
    "Each $10 includes $20 of usage. Pay with Link or a saved card." => "每 $10 含 $20 用量，可用 Link 或已保存的银行卡支付。",
    "Sign in again" => "重新登录",
    "Opening billing…" => "正在打开账单页面…",
    "Payment & invoices ↗" => "支付与发票 ↗",
    "Refreshing…" => "正在刷新…",
    "Refresh" => "刷新",
    "Signing out…" => "正在退出登录…",
    "Confirm sign out" => "确认退出登录",
    "Sign out" => "退出登录",
    "Thread" => "会话",
    "Project" => "项目",
    "Open a project folder" => "打开项目文件夹",
    "New thread in the default directory" => "在默认目录中新建会话",
    "Hide sidebar (Ctrl+B)" => "隐藏侧边栏 (Ctrl+B)",
    "New branch name, e.g. feature/search" => "新分支名称，例如 feature/search",
    "Enter a new branch name." => "请输入新的分支名称。",
    "Creating worktree in {}…" => "正在 {} 中创建工作树…",
    "New worktree in {}" => "在 {} 中新建工作树",
    "Search accounts…" => "搜索账号…",
    "Paste the code or callback URL" => "粘贴授权码或回调 URL",
    "Paste your API key" => "粘贴你的 API 密钥",
    "Sign in to {}" => "登录 {}",
    "Test all" => "全部测试",
    "Testing all…" => "正在全部测试…",
    "Paste an API key first." => "请先粘贴 API 密钥。",
    "Account connected." => "账号已连接。",
    "Account connected. This session now uses it." => "账号已连接，本会话已改用该账号。",
    "The live test did not finish. Check your network and try again." => "实时测试未完成，请检查网络后重试。",
    "Sign-in failed: the authorization code has expired. Offline preview: no browser was opened and no credentials were changed." => "登录失败：授权码已过期。离线预览：未打开浏览器，也未改动任何凭据。",
    "Choose a provider below to sign in." => "请在下方选择一个服务商来登录。",
    "That provider is not available here. Choose one below." => "此处不支持该服务商，请在下方选择。",
    "Sign-in is disabled in the offline preview. No credentials were changed." => "离线预览中无法登录，凭据未做任何改动。",
    "Credentials were saved, but the provider could not be verified. If this session does not switch, choose another model. You do not need to reuse the sign-in code." => "凭据已保存，但无法验证该服务商。如果本会话没有切换，请选择其他模型。无需重复使用登录码。",
    "Could not connect to Jcode. Try again when the connection is restored." => "无法连接 Jcode，请在连接恢复后重试。",
    "Could not save this API key. Check the key and try again." => "无法保存该 API 密钥，请检查后重试。",
    "Paste the code or callback URL from your browser first." => "请先粘贴浏览器中的授权码或回调 URL。",
    "Send one small live request through every connected account to confirm each one works. Uses a little quota or credit." => "通过每个已连接的账号发送一次小的实时请求来确认都可用。会消耗少量额度或余额。",
    "Session creation failed" => "会话创建失败",
    "Session creation failed: {}" => "会话创建失败：{}",
    "Retrying connection to {}…" => "正在重新连接 {}…",
    "Retrying connection to the default machine…" => "正在重新连接默认机器…",
    "New local session" => "新的本地会话",
    "Connecting to this computer…" => "正在连接本机…",
    "Local server: {}" => "本地服务器：{}",
    "Not sent. Your draft and queued prompts are preserved." => "未发送。你的草稿和排队提示已保留。",
    "This panel shares your cloud VM. Enter queues your prompt until connected." => "此面板共享你的云端虚拟机。连接前按 Enter 会将提示排队。",
    "Enter queues your prompt until the connection is ready." => "连接就绪前按 Enter 会将提示排队。",
    "SSH alias or user@hostname" => "SSH 别名或 user@hostname",
    "Could not save machines: {}" => "无法保存机器列表：{}",
    "Connecting to {}…" => "正在连接 {}…",
    "Could not save default: {}" => "无法保存默认设置：{}",
    "Not set" => "未设置",
    "This computer" => "本机",
    "Cloud" => "云端",
    "Default directory on this computer" => "本机上的默认目录",
    "Cloud directory: ~ (remote home)" => "云端目录：~（远程主目录）",
    "SSH · {} · ~ (remote home)" => "SSH · {} · ~（远程主目录）",
    "{} · Change directory…" => "{} · 更改目录…",
    "Local directory: {} · Change…" => "本地目录：{} · 更改…",
    "Personal cloud alpha (existing sessions only)" => "个人云 alpha（仅限已有会话）",
    "Your own machine, run by Jcode. Sleeps when idle." => "由 Jcode 运行的专属机器，空闲时会休眠。",
    "✓ Default" => "✓ 默认",
    "Set default" => "设为默认",
    "Checking your Jcode Cloud machine…" => "正在检查你的 Jcode Cloud 机器…",
    "Request failed. Retrying automatically" => "请求失败，正在自动重试",
    "Request failed. Retried automatically" => "请求失败，已自动重试",
    "Response interrupted" => "响应已中断",
    "Response stopped: error" => "响应已停止：错误",
    "Response stopped: session crashed" => "响应已停止：会话崩溃",
    "Response stopped: provider guardrail" => "响应已停止：服务商限制",
    "Response stopped: limit reached" => "响应已停止：已达上限",
    "Response stopped" => "响应已停止",
    "Stop requested by you" => "已由你请求停止",
    "You interrupted this response. Waiting for the runtime to confirm cancellation." => "你中断了这次响应，正在等待运行时确认取消。",
    "The runtime confirmed this response was interrupted." => "运行时已确认该响应被中断。",
    "The runtime reports that the session crashed. No further details were provided." => "运行时报告会话已崩溃，未提供更多细节。",
    "The runtime reports that the response failed. No further details were provided." => "运行时报告响应失败，未提供更多细节。",
    "The response may still be running." => "该响应可能仍在运行。",
    "{} The response may still be running." => "{} 该响应可能仍在运行。",
    "Response stopped before the tool result was received." => "响应已停止，未收到工具结果。",
    "Connection lost. Reconnecting…" => "连接已断开，正在重连…",
    "lost: {}" => "已断开：{}",
    "Provider stop reason: {}" => "服务商停止原因：{}",
    "{} Reconnecting…" => "{} 正在重连…",
    "Can't reach the Jcode runtime." => "无法连接 Jcode 运行时。",
    "The Jcode runtime isn't running." => "Jcode 运行时未在运行。",
    "Can't access the Jcode runtime. It may belong to another user." => "无法访问 Jcode 运行时，它可能属于其他用户。",
    "Lost connection to the Jcode runtime." => "与 Jcode 运行时的连接已断开。",
    "The request timed out." => "请求超时。",
    "**Commands**" => "**命令**",
    "Show help and keyboard shortcuts" => "显示帮助和键盘快捷键",
    "Alias for /help" => "/help 的别名",
    "List or switch models" => "列出或切换模型",
    "Alias for /model" => "/model 的别名",
    "Show the session todo list as a card in the chat" => "在聊天中以卡片形式显示会话待办列表",
    "Alias for /todos" => "/todos 的别名",
    "Show git status for the session working directory" => "显示会话工作目录的 git 状态",
    "List or change Desktop color themes" => "列出或更改桌面配色主题",
    "Alias for /colors" => "/colors 的别名",
    "List registered Desktop hotkeys and contexts" => "列出已注册的桌面快捷键及其上下文",
    "Make logical commits from current changes" => "根据当前改动生成合理的提交",
    "Make logical commits from current changes, then push" => "根据当前改动生成合理的提交并推送",
    "Alias for /commit-push" => "/commit-push 的别名",
    "Set reasoning effort (none/minimal/low/medium/high/xhigh/max)" => "设置推理强度（none/minimal/low/medium/high/xhigh/max）",
    "Toggle fast mode" => "切换快速模式",
    "Show/change default text alignment" => "显示或更改默认文本对齐方式",
    "Show/hide the model's thinking text (off/full/current)" => "显示或隐藏模型的思考文本（off/full/current）",
    "Alias for /thinking-display" => "/thinking-display 的别名",
    "Cancel the current prompt or operation" => "取消当前提示或操作",
    "Clear conversation history" => "清空对话历史",
    "Clear the view only, keeping context" => "仅清空视图，保留上下文",
    "Alias for /cls" => "/cls 的别名",
    "Compact context" => "压缩上下文",
    "Show current version" => "显示当前版本",
    "Show session info and tokens" => "显示会话信息和 token 用量",
    "List Desktop keybindings and contexts" => "列出桌面快捷键绑定及其上下文",
    "Alias for /keys" => "/keys 的别名",
    "Cycle or set diff display mode (off/inline/full/pinned/file)" => "切换或设置 diff 显示模式（off/inline/full/pinned/file）",
    "Check for pi-gui updates" => "检查 pi-gui 更新",
    "Restart with current binary" => "使用当前二进制重启",
    "Open session picker" => "打开会话选择器",
    "Alias for /resume" => "/resume 的别名",
    "Bookmark session for easy access" => "收藏会话以便快速打开",
    "Remove bookmark from session" => "取消会话收藏",
    "Rename current session" => "重命名当前会话",
    "Fork session into a new window (optional prompt)" => "在新窗口中分叉会话（可选提示）",
    "Alias for /fork" => "/fork 的别名",
    "Exit pi-gui" => "退出 pi-gui",
    "Voice unavailable" => "语音不可用",
    "Stop and send transcription" => "停止并发送转录",
    "Dismiss or cancel voice request" => "关闭或取消语音请求",
    "Jev · Choosing a route" => "Jev · 正在选择路由",
    "Jev · Could not choose" => "Jev · 无法选择",
    "Jev · Decision" => "Jev · 决策",
    "Coding agent" => "编码智能体",
    "Open an existing conversation" => "打开已有对话",
    "Quick action" => "快捷操作",
    "New conversation" => "新对话",
    "Next conversation" => "下一个对话",
    "Previous conversation" => "上一个对话",
    "Open: {}" => "打开：{}",
    "{}% yes" => "{}% 是",
    "Waiting…" => "等待中…",
    "Not returned" => "未返回",
    "Question ID: {}" => "问题 ID：{}",
    "Yes: {}" => "是：{}",
    "No: {}" => "否：{}",
    "Session: {}" => "会话：{}",
    "No working directory" => "没有工作目录",
    "Hide full questions and candidates" => "隐藏完整问题和候选",
    "Show full questions and candidates" => "显示完整问题和候选",
    "Voice transcription request timed out" => "语音转录请求超时",
    "Failed" => "失败",
    "Updating draft…" => "正在更新草稿…",
    "Writing draft…" => "正在撰写草稿…",
    "Draft saved" => "草稿已保存",
    "Draft updated" => "草稿已更新",
    "Sent" => "已发送",
    "Not saved" => "未保存",
    "Updated draft" => "已更新的草稿",
    "Reply" => "回复",
    "Reply draft" => "回复草稿",
    "Email" => "邮件",
    "Email draft" => "邮件草稿",
    "To" => "收件人",
    "Cc" => "抄送",
    "Subject" => "主题",
    "(no subject)" => "（无主题）",
    "Show {} more line" => "再显示 {} 行",
    "Show {} more lines" => "再显示 {} 行",
    "Earlier revision" => "较早版本",
    "Earlier draft" => "较早的草稿",
    "Superseded · updated below" => "已被取代 · 下方为更新后的内容",
    "Superseded · sent below" => "已被取代 · 下方为已发送的内容",
    "Superseded · deleted below" => "已被取代 · 下方为已删除的内容",

    "Connected" => "已连接",
    "Panel width 25%" => "面板宽度 25%",
    "Panel width 50%" => "面板宽度 50%",
    "Panel width 75%" => "面板宽度 75%",
    "Panel width 100%" => "面板宽度 100%",
    "recent" => "最近",
    "likely" => "可能常用",
    "Type something…" => "输入内容…",
    "Thinking" => "思考中",
    "Responding" => "回复中",
    "Working" => "处理中",
    "{} tokens" => "{} 个 token",
    "~{} of {}" => "~{} / {}",
    "Confidence: {}" => "置信度：{}",
    "Other" => "其他",
    "{} of {} complete" => "{} / {} 已完成",
    "call {} · {} · {}" => "调用 {} · {} · {}",
    "\n… {} lines hidden …\n" => "\n… 已隐藏 {} 行 …\n",
    "Closed feedback loop" => "反馈闭环",
    "Relevance" => "相关性",
    "Coverage" => "覆盖度",
    "Traceability" => "可追溯性",
    "Delivery" => "交付",
    "✓ All quality gates passing" => "✓ 所有质量门槛均通过",
    "Two-hour continuous cutoff, including active work. Monthly exhaustion or idle shutdown can stop it earlier. Save work before shutdown." => "连续使用两小时后会被切断，进行中的工作也计入。月度额度耗尽或空闲关停可能更早结束。关停前请保存工作。",
    "Reusing recently verified cloud VM..." => "正在复用最近验证过的云主机…",
    "Invalid cloud readiness receipt: {}" => "云就绪凭证无效：{}",
    "Cloud readiness receipt is stale or unsafe." => "云就绪凭证已过期或不安全。",
    "Personal cloud is not configured: ~/.config/jcode/cloud-alpha.json is required. No local session was opened." => "未配置个人云：需要 ~/.config/jcode/cloud-alpha.json。未打开本地会话。",
    "Personal cloud helper is missing: ~/.local/bin/jcode-cloud-alpha" => "缺少个人云辅助程序：~/.local/bin/jcode-cloud-alpha",
    "Cannot read cloud helper output: {}" => "无法读取云辅助程序输出：{}",
    "Cloud helper output exceeded the safety limit." => "云辅助程序输出超出安全上限。",
    "Cloud operations are disabled in offline tests and screenshots." => "离线测试和截图中已禁用云操作。",
    "Personal cloud alpha is unsupported on this platform: the helper requires Unix process-group cancellation. No cloud helper or session was started." => "此平台不支持个人云 alpha：辅助程序需要 Unix 进程组取消。未启动云辅助程序或会话。",
    "Cannot find home directory" => "找不到主目录",
    "Cannot run cloud helper: {}" => "无法运行云辅助程序：{}",
    "Cloud helper failed: {}" => "云辅助程序失败：{}",
    "Cloud helper timed out. Check cloud status before retrying." => "云辅助程序超时。重试前请检查云状态。",
    "Cloud helper output timed out." => "云辅助程序输出超时。",
    "Cannot reap cloud helper: {}" => "无法回收云辅助进程：{}",
    "Cloud {} failed: {}" => "云 {} 失败：{}",
    "Cloud readiness expired or changed during model synchronization. Retry Connect." => "模型同步期间云就绪状态已过期或改变。请重新连接。",
    "Cloud readiness changed while waking. Retry Connect." => "唤醒期间云就绪状态已改变。请重新连接。",
    "Cloud readiness identity unavailable." => "云就绪身份不可用。",
    "Waiting for shared VM {}…" => "正在等待共享虚拟机 {}…",
    "{} is awake. Connecting…" => "{} 已唤醒，正在连接…",
    "{} No local fallback. Retry Connect when ready." => "{} 没有本地回退方案。就绪后请重新连接。",
    "Invalid cloud status: {}" => "云状态无效：{}",
    "Cloud allowance ≤{}m. Save work!" => "云额度剩余 ≤{} 分钟。请保存工作！",
    "Cloud cutoff ≤{}m. Save work!" => "云将在 ≤{} 分钟后切断。请保存工作！",
    "Cloud status not yet available. {}" => "云状态尚不可用。{}",
    " Status unavailable: {}" => " 状态不可用：{}",
    "{} · Monthly remaining: {}h {}m of {}h {}m (last checked). Maximum continuous lease: {}h. {}" => "{} · 月度剩余：{} 小时 {} 分钟 / {} 小时 {} 分钟（上次检查）。最长连续租期：{} 小时。{}",
    " Two-hour cutoff in ≤{}m.{}" => " 两小时切断将在 ≤{} 分钟后发生。{}",
    " Warning: lease ends soon and active agents will stop." => " 警告：租期即将结束，进行中的代理将停止。",
    "Connecting to {}" => "正在连接 {}",
    "message failed: {}" => "消息发送失败：{}",
    "Failed to {} session: {}" => "{}会话失败：{}",
    "Could not open Gmail: {}" => "无法打开 Gmail：{}",
    "save" => "保存",
    "unsave" => "取消保存",
    "Choose provider" => "选择服务商",
    "Prepare secure sign-in" => "准备安全登录",
    "Approve access" => "批准访问",
    "Paste API key" => "粘贴 API 密钥",
    "Save key securely" => "安全保存密钥",
    "Selected" => "已选择",
    "Sign-in link ready" => "登录链接已就绪",
    "Approved in browser" => "已在浏览器中批准",
    "Approved" => "已批准",
    "Key received" => "已收到密钥",
    "Saved" => "已保存",
    "Creating a private sign-in link…" => "正在创建私密登录链接…",
    "Checking your code…" => "正在验证代码…",
    "Enter the code below on the sign-in page. This window continues automatically." => "请在登录页面输入下方代码。此窗口会自动继续。",
    "We opened the sign-in page in your browser. Approve access there and this step completes automatically." => "我们已在浏览器中打开登录页面。在那里批准访问后，此步骤会自动完成。",
    "Approve access in your browser, then paste the code it shows." => "请在浏览器中批准访问，然后粘贴它显示的代码。",
    "Device code: {}" => "设备代码：{}",
    "Paste the full address your browser ended on. It stays private." => "粘贴浏览器最终停留的完整地址。它不会被公开。",
    "Automatic return is unavailable here. After approving, paste the full localhost address from your browser. It stays private." => "此处无法自动返回。批准后，请粘贴浏览器中的完整 localhost 地址。它不会被公开。",
    "The code stays private and is never sent to chat." => "代码不会被公开，也不会发送到对话中。",
    "Saving your credentials and testing the connection…" => "正在保存凭据并测试连接…",
    "Your key is saved in Jcode's private credential store, never in chat." => "你的密钥保存在 Jcode 的私密凭据库中，绝不会进入对话。",
    "Saving your API key securely…" => "正在安全保存 API 密钥…",
    "Change" => "更改",
    "Copy code" => "复制代码",
    "Paste from clipboard" => "从剪贴板粘贴",
    "Finish sign-in" => "完成登录",
    "Start a new sign-in" => "重新开始登录",
    "Open sign-in page again" => "重新打开登录页面",
    "Copy link" => "复制链接",
    "Paste callback URL instead" => "改为粘贴回调 URL",
    "Pick a different model" => "选择其他模型",
    "just now" => "刚刚",
    "Usage history unavailable" => "使用历史不可用",
    "tracked turn" => "次已记录轮次",
    "tracked turns" => "次已记录轮次",
    "Last used {}" => "上次使用：{}",
    "Last use unknown" => "上次使用时间未知",
    "{} {} · {}" => "{} {}，{}",
    "prior selection" => "次先前选择",
    "prior selections" => "次先前选择",
    "Selected {}" => "上次选择：{}",
    "Selection time unknown" => "选择时间未知",
    "{} {} · {} · No tracked turns" => "{} {}，{} · 无已记录轮次",
    "No recorded usage yet" => "尚无使用记录",
    "API key" => "API 密钥",
    "Subscription" => "订阅",
    "Cloud credentials" => "云端凭据",
    "Other models" => "其他模型",
    "Show fewer models" => "收起部分模型",
    "Show {} more models" => "再显示 {} 个模型",
    "Cloud machine" => "云主机",
    "Jcode installed" => "Jcode 已安装",
    "Secure connection" => "安全连接",
    "Jcode session" => "Jcode 会话",
    "Stopped after {}s" => "{} 秒后停止",
    "Connected in {}s" => "{} 秒内连接成功",
    "{}s elapsed · {}s on this step" => "已用 {} 秒 · 本步骤 {} 秒",
    "{}s elapsed · waiting for readiness checks" => "已用 {} 秒 · 等待就绪检查",
    "Waiting" => "等待中",
    "{} tokens in · {} out{}" => "{} 个输入 token · {} 个输出 token{}",
    " · {} requests" => " · {} 次请求",
    "Measuring…" => "测量中…",
    "Not reported" => "未报告",
    "{}s audio · Nari" => "{} 秒音频 · Nari",
    "Not measured" => "未测量",
    "Jev context" => "Jev 上下文",
    "Transcription" => "转写",
    "Total (est.)" => "合计（估算）",
    "{} tok {}" => "{} 个 token {}",
    "Jev …" => "Jev 计算中…",
    "Jev n/a" => "Jev 不可用",
    "audio n/a" => "音频不可用",
    "{}s {}" => "{} 秒 {}",
    "{} · {} · {} est." => "{} · {} · {}（估算）",
    "{}: {} {}" => "{}：{} {}",
    " · Selected route" => " · 已选择该路由",
    "Details" => "详情",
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
