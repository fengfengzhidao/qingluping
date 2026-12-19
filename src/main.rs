#![windows_subsystem = "windows"]
mod audio;
mod config;
mod desktop;
mod effects;
mod engine;
mod explorer;
mod keys;
mod outline;
mod preferences;
mod prompter;
mod region_menu;
mod selector;
mod shortcut_overlay;
mod sound_menu;
mod tray;
mod updates;
use engine::{Action, Event};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::{cell::RefCell, rc::Rc, sync::mpsc, thread, time::Duration};
use windows_capture::window::Window as Target;

slint::slint! {
    #[edition = "1.19"]
    import { CheckBox, ComboBox, Palette, LineEdit, Button, ScrollView } from "std-widgets.slint";
    component Tool inherits Rectangle {
        in property <string> glyph;
        in property <string> label;
        in property <color> ink: #2766af;
        callback clicked();
        border-radius: 8px;
        background: hit.pressed ? #d9e6f8 : hit.has-hover ? #ecf3fb : transparent;
        VerticalLayout {
            spacing: 2px; padding-top: 4px; padding-bottom: 4px;
            Text { text: root.glyph; font-family: "Segoe MDL2 Assets"; color: root.ink; font-size: 26px; horizontal-alignment: center; vertical-alignment: center; }
            Text { text: root.label; font-size: 13px; color: #203b56; horizontal-alignment: center; vertical-alignment: center; }
        }
        hit := TouchArea { mouse-cursor: pointer; clicked => { root.clicked(); } }
    }
    component ModeTab inherits Rectangle {
        in property <bool> active;
        in property <bool> available;
        in property <string> label;
        callback choose();
        width: 105px; border-radius: 6px;
        background: active ? #e4efff : tap.has-hover ? #f1f5fa : transparent;
        Text { text: root.label; font-size: 14px; font-weight: root.active ? 650 : 400; color: root.active ? #155aab : #50627a; vertical-alignment: center; horizontal-alignment: center; }
        tap := TouchArea { enabled: root.available; mouse-cursor: pointer; clicked => { root.choose(); } }
    }
    export component CountIn inherits Window {
        no-frame:true; always-on-top:true; width: 204px; height: 76px;
        default-font-family:"Microsoft YaHei UI"; background:#183855;
        in property<int> seconds;
        callback cancel();
        HorizontalLayout {
            padding:14px; spacing:10px;
            Text { text:root.seconds + " 秒后开始"; color:white; font-size:17px; font-weight:600; vertical-alignment:center; }
            Button { text:"取消"; clicked=>{root.cancel();} }
        }
    }
    export component Panel inherits Window {
        icon: @image-url("../assets/logo.png"); title: "轻录屏"; init => { Palette.color-scheme = ColorScheme.light; }
        width: 466px; height: 123px + (root.info == "" ? 0px : 27px); background: #ffffff;
        default-font-family: "Microsoft YaHei UI";
        in property <bool> audio-only;
        in-out property <bool> sound-system: true;
        in-out property <int> sound-mic;
        in property <string> screen-name: "主显示器 · 全屏";
        in property <[string]> targets;
        in-out property <int> selected;
        in-out property <bool> system-audio;
        in property <[string]> microphones;
        in-out property <int> mic;
        in-out property <int> encoder;
        in property <bool> busy;
        in property <bool> recording;
        in property <bool> paused;
        in property <bool> editing;
        in property <string> elapsed: "00:00:00";
        in property <string> usage: "准备录制";
        in property <string> info: "";
        callback action(int);
        callback picked();
        in property <bool> picking;
        in property <int> countdown;
        in property <float> system-level;
        in property <float> mic-level;
        VerticalLayout {
            padding: 9px; spacing: 4px;
            if root.countdown > 0: HorizontalLayout { height:32px; Text { text: root.countdown + " 秒后开始" + (root.audio-only ? "录音" : "录制"); color:#155aab; font-size:16px; vertical-alignment:center; } Button { text:"取消倒计时"; clicked => {root.action(0);} } }
            if !root.recording && root.countdown == 0: HorizontalLayout {
                height: 32px; spacing: 6px;
                ModeTab { label: "视频录制"; active: !root.audio-only; available: !root.busy && !root.editing; choose => {root.action(8);} }
                ModeTab { label: "音频录制"; active: root.audio-only; available: !root.busy && !root.editing; choose => {root.action(9);} }
                Rectangle { horizontal-stretch: 1; }
                Rectangle {
                    width: 76px; border-radius: 7px;
                    background: gear.has-hover ? #edf3fb : transparent;
                    HorizontalLayout {
                        padding-left: 12px; padding-right: 12px; spacing: 6px;
                        Text { text: "\u{e713}"; font-family: "Segoe MDL2 Assets"; font-size: 16px; color: #456080; vertical-alignment: center; }
                        Text { text: "设置"; font-size: 13px; color: #364f6b; vertical-alignment: center; }
                    }
                    gear := TouchArea { enabled: !root.busy && !root.editing; mouse-cursor: pointer; clicked => { root.action(6); } }
                }
            }
            if root.recording: Rectangle {
                height: 32px;
                HorizontalLayout {
                    padding-left: 12px; padding-right: 12px; spacing: 12px;
                    Text { text: root.paused ? "已暂停" : root.audio-only ? "录音中" : "录制中"; color: root.paused ? #aa680d : #d33742; font-size: 14px; font-weight: 600; vertical-alignment: center; }
                    for level[i] in [root.system-level, root.mic-level]: HorizontalLayout {
                        visible: i == 0 ? (root.audio-only ? root.sound-system : root.system-audio) : (root.audio-only ? root.sound-mic : root.mic)>0;
                        width: 76px; spacing: 4px;
                        Text { text: i==0 ? "系统" : "话筒"; font-size:11px; color:#486582; vertical-alignment:center; }
                        Rectangle { height:6px; width:46px; y:13px; background:#dde7f1; border-radius:3px;
                            Rectangle { x: 0px; width: parent.width * level; background:level > 0.94 ? #db4141 : #0da67c; border-radius:3px; }
                        }
                    }
                    Text { text: root.audio-only ? (root.sound-system ? "系统声音" : "") + (root.sound-system && root.sound-mic > 0 ? " + " : "") + (root.sound-mic > 0 ? root.microphones[root.sound-mic] : "") : root.selected == 0 ? root.screen-name : root.targets[root.selected]; color: #486582; font-size: 13px; overflow: elide; horizontal-alignment: right; vertical-alignment: center; }
                }
            }
            Rectangle {
                opacity: root.editing || (root.busy && !root.recording) ? 0.5 : 1;
                if !root.recording && !root.audio-only: HorizontalLayout {
                    Tool { label: "录制"; glyph: "\u{e7c8}"; ink: #e13a46; clicked => {root.action(0);} }
                    Tool { label: "截图"; glyph: "\u{e722}"; clicked => {root.action(2);} }
                    Tool { label: "录制区域"; glyph: "\u{e7a8}"; clicked => {root.action(7);} }
                    Tool { label: "提词器"; glyph: "\u{e8a4}"; ink: #7952bc; clicked => {root.action(14);} }
                    Tool { label: "打开"; glyph: "\u{e838}"; ink: #ce820e; clicked => {root.action(3);} }
                    Tool { label: "编码"; glyph: "\u{e714}"; clicked => {root.action(11);} }
                    Tool { label: "声音"; glyph: root.mic>0 ? "\u{e720}" : root.system-audio ? "\u{e767}" : "\u{e74f}"; ink: #098673; clicked => {root.action(10);} }
                }
                if root.audio-only && !root.recording: HorizontalLayout {
                    Tool { label: "录音"; glyph: "\u{e7c8}"; ink: #e13a46; clicked => {root.action(0);} }
                    Tool { label: "打开"; glyph: "\u{e838}"; ink: #ce820e; clicked => {root.action(3);} }
                    Tool { label: "编码"; glyph: "\u{e8d6}"; clicked => {root.action(11);} }
                    Tool { label: "声音"; glyph: root.sound-mic>0 ? "\u{e720}" : root.sound-system ? "\u{e767}" : "\u{e74f}"; ink: #098673; clicked => {root.action(10);} }
                }
                if root.recording: HorizontalLayout {
                    Tool { width: 72px; label: "停止"; glyph: "\u{e71a}"; ink: #da3544; clicked => {root.action(0);} }
                    Tool { width: 72px; label: root.paused ? "继续" : "暂停"; glyph: root.paused ? "\u{e768}" : "\u{e769}"; ink: root.paused ? #098673 : #d48115; clicked => {root.action(1);} }
                    if !root.audio-only: Tool { width: 72px; label: "截图"; glyph: "\u{e722}"; clicked => {root.action(2);} }
                    if !root.audio-only: Tool { width: 64px; label: "提词器"; glyph: "\u{e8a4}"; ink: #7952bc; clicked => {root.action(14);} }
                    VerticalLayout {
                        padding-left: 10px;
                        Text { text: root.elapsed; font-family: "Consolas"; font-size: 29px; color: #183855; vertical-alignment: center; }
                        Text { text: root.usage; font-size: 12px; color: #466584; vertical-alignment: center; }
                    }
                }
            }
            if root.info != "": Text { height: 23px; text: root.info; font-size: 12px; color: #516a82; horizontal-alignment: center; overflow: elide; vertical-alignment: center; }
        }
    }
    component Label inherits Text { color: #30465d; font-size: 13px; vertical-alignment: center; }
    component Section inherits Label { font-weight: 700; color: #2165ac; font-size: 15px; }
    export struct WindowRow { title:string, app:string, ready:bool, minimized:bool }
    export component Chooser inherits Window {
        icon: @image-url("../assets/logo.png"); title: "选择录制目标";
        width: 646px; height: 526px; background: #f4f7fb;
        default-font-family: "Microsoft YaHei UI";
        init => { Palette.color-scheme = ColorScheme.light; }
        in property <[WindowRow]> rows;
        in property <string> notice;
        in property <int> current: -1;
        in property <string> region;

        callback choose(int);
        callback position(int,float);
        in-out property <length> scroll <=> view.content-y;
        HorizontalLayout {
            x: 16px; y: 12px; width: parent.width - 32px; height: 36px; spacing: 10px;

            if root.region != "": Button { text: root.region; clicked => {root.choose(-2);} }
            Button { text: "框选区域"; clicked => {root.choose(-3);} }
            Rectangle { horizontal-stretch: 1; }
            Button { text: "刷新"; clicked => {root.choose(-4);} }
        }
        Text { x: 18px; y: 60px; text: "可录制窗口  ·  " + root.rows.length; color: #415c79; font-weight: 600; font-size: 13px; }
        Text { x: 270px; width: 356px; y: 60px; text: root.notice != "" ? root.notice : "点击窗口即可选择"; horizontal-alignment: right; color: #667b95; font-size: 12px; }
        if root.rows.length == 0: Text { text: "暂无可录制窗口，请打开应用后刷新"; horizontal-alignment: center; vertical-alignment: center; color: #617c98; }
        view := ScrollView {
            x: 16px; y: 86px; width: 624px; height: 424px;
            content-width: self.visible-width;
            VerticalLayout {
                width: view.visible-width; spacing: 8px;
                for item[i] in root.rows: Rectangle {
                    width: 602px; height: max(98px, caption.preferred-height + 52px);
                    background: root.current == i ? #e7f1ff : hit.has-hover ? #edf5ff : white;
                    border-color: root.current == i || hit.has-hover ? #4385d8 : #dde6ef;
                    border-width: 1px; border-radius: 9px;
                    property <float> top: self.absolute-position.y / 1px;
                    changed top => {root.position(i,self.top);}
                    init => { root.position(i,self.top); }
                    Rectangle {
                        x: 11px; y: 10px; width: 142px; height: 78px; background: #e9eef5; border-radius: 4px;
                        if !item.ready: Text { text: item.minimized ? "已最小化" : "暂无预览"; color: #617c98; font-size: 12px; vertical-alignment: center; horizontal-alignment: center; }
                    }
                    Text { x: 168px; y: 15px; width: 406px; text: item.app + (item.minimized ? "   ·   点击还原并选择" : ""); color: #547293; font-size: 12px; overflow: elide; }
                    caption := Text { x: 168px; y: 39px; width: 406px; text: item.title; color: #152f4d; font-size: 14px; wrap: word-wrap; }
                    if root.current == i: Text { x: 575px; y: 15px; text: "\u{e73e}"; font-family: "Segoe MDL2 Assets"; color: #1769c6; }
                    hit := TouchArea { mouse-cursor: pointer; clicked => {root.choose(i);} }
                }
            }
        }
    }
    component Shortcut inherits Rectangle {
        in-out property <string> text;
        callback capture(string,bool,bool,bool) -> string;
        height: 32px;
        border-width: 1px; border-radius: 5px;
        border-color: listener.has-focus ? #1471cf : #d3dce6;
        background: listener.has-focus ? #e9f4ff : white;
        Text { x: 8px; width: parent.width - 12px; color: #193957; font-size: 13px; vertical-alignment: center; text: root.text; overflow: elide; }
        listener := FocusScope {
            key-pressed(event) => {
                if event.text == Key.Tab {return reject;}
                if event.text == Key.Escape {self.clear-focus();return accept;}
                let combo = root.capture(event.text,event.modifiers.control,event.modifiers.alt,event.modifiers.shift);
                if combo != "" {root.text = combo;}
                return accept;
            }
        }
        TouchArea { mouse-cursor: pointer; clicked => { listener.focus(); } }
    }
    export component Preferences inherits Window {
        in property <string> version;
        in property <string> update-status: "尚未检查更新";
        in property <bool> has-update;
        in-out property <int> quality <=> quality-field.current-index;
        in-out property <int> fps <=> fps-field.current-index;
        in-out property <int> resolution <=> resolution-field.current-index;
        in-out property <int> delay <=> delay-field.current-index;
        in-out property <bool> clicks <=> clicks-field.checked;
        in-out property <bool> combos <=> combos-field.checked;
        pure callback key-preview(int,int,int) -> image;
        in-out property <int> key-style <=> key-style-field.current-index;
        in-out property <int> key-size <=> key-size-field.current-index;
        in-out property <int> key-duration <=> key-duration-field.current-index;
        in-out property <int> key-rows <=> key-rows-field.current-index;
        in-out property <int> camera <=> camera-field.current-index;
        in-out property <int> cam-size <=> cam-size-field.current-index;
        in-out property <bool> to-tray <=> to-tray-field.checked;
        in-out property <bool> auto-hide <=> hide-field.checked;
        in-out property <string> naming <=> naming-field.text;
        pure callback example(string,string) -> string;
        in-out property <bool> updates <=> updates-field.checked;
        icon: @image-url("../assets/logo.png"); title: "轻录屏设置"; width: 620px; height: 364px;
        background: #fafcff; default-font-family: "Microsoft YaHei UI";
        init => { Palette.color-scheme = ColorScheme.light; }
        in-out property <string> start <=> a.text;
        in-out property <string> pause <=> b.text;
        in-out property <string> photo <=> c.text;
        in-out property <string> directory <=> dir.text;
        in-out property <string> number <=> num.text;
        in-out property <int> encoder <=> codecs.current-index;
        in-out property <string> notice;
        callback command(int);
        callback capture(string,bool,bool,bool) -> string;
        in-out property <int> page;
        in-out property <int> format <=> formats.current-index;
        in-out property <int> rate <=> rates.current-index;
        in-out property <int> bitrate <=> bitrates.current-index;
        Rectangle {
            x: 14px; y: 14px; width: 126px; height: 276px;
            background: #eef3fa; border-radius: 8px;
            for name[i] in ["视频录制","音频录制","快捷键","文件保存","画面叠加","通用设置"]: Rectangle {
                x: 6px; y: 6px + i * 39px; width: 114px; height: 36px; border-radius: 6px;
                background: (root.page==i || (root.page==6 && i==4)) ? #d6e8ff : tap.has-hover ? #e3edf9 : transparent;
                Text { text: name; color: (root.page==i || (root.page==6 && i==4)) ? #155aab : #3e536e; font-weight: (root.page==i || (root.page==6 && i==4)) ? 650 : 400; font-size: 14px; vertical-alignment: center; horizontal-alignment: center; }
                tap := TouchArea { mouse-cursor: pointer; clicked => {root.page=i;root.notice="";} }
            }
            Text {
                x: 6px; y: parent.height - 40px; width: parent.width - 12px; height: 28px;
                text: "轻录屏  " + root.version; font-size: 12px; color: #597592;
                horizontal-alignment: center; vertical-alignment: center; overflow: elide;
            }
        }
        Rectangle {
            x: 152px; y: 14px; width: 454px; height: 276px;
            background: white; border-color: #dce5f1; border-width: 1px; border-radius: 8px;
            Rectangle {
                visible: root.page==0;
                Section { x: 20px; y: 20px; text: "视频录制"; }
                Label { x: 20px; y: 70px; text: "视频编码器"; }
                codecs := ComboBox { x: 128px; y: 62px; width: 304px; height: 34px; model: ["自动 · 优先 GPU 硬件编码","NVIDIA NVENC","Intel Quick Sync (QSV)","AMD AMF","CPU · x264"]; }
                Label { x: 20px; y: 118px; text: "画质"; }
                quality-field := ComboBox { x:128px; y:110px; width:304px; height:34px; model:["标准 · 均衡","高清 · 文件较大","经济 · 节省空间"]; }
                Label { x: 20px; y: 166px; text: "帧率"; }
                fps-field := ComboBox { x:128px; y:158px; width:304px; height:34px; model:["30 FPS","60 FPS","24 FPS","15 FPS"]; }
                Label { x: 20px; y: 214px; text: "输出尺寸"; }
                resolution-field := ComboBox { x:128px; y:206px; width:304px; height:34px; model:["原始尺寸","最大 1920 × 1080","最大 1280 × 720"]; }
            }
            Rectangle {
                visible: root.page==4;
                Section { x:20px; y:20px; text:"画面叠加"; }
                clicks-field := CheckBox { x:20px; y:60px; text:"鼠标点击波纹（左键蓝色，右键橙色）"; }
                combos-field := CheckBox { x:20px; y:96px; text:"快捷键显示（左下角）"; }
                Button { x:310px; y:90px; width:122px; height:32px; text:"显示样式…"; clicked=>{root.page=6;root.notice="";} }
                Label { x:20px; y:144px; text:"默认摄像头"; }
                camera-field := ComboBox { x:128px; y:136px; width:304px; height:34px; model:["关闭","右下角","左下角","右上角","左上角"]; }
                Label { x:20px; y:190px; text:"画中画大小"; }
                cam-size-field := ComboBox { x:128px; y:182px; width:304px; height:34px; enabled:root.camera>0; model:["中 · 25%","小 · 20%","大 · 33%"]; }
                Label { x:20px; y:236px; text:"仅写入视频。录制敏感操作前请关闭快捷键显示。"; color:#597592; }
            }
            Rectangle {
                visible: root.page==6;
                Section { x:20px; y:20px; text:"快捷键显示样式"; }
                Button { x:308px; y:14px; width:124px; height:30px; text:"返回画面叠加"; clicked=>{root.page=4;} }
                Label { x:20px; y:65px; text:"样式"; }
                key-style-field := ComboBox { x:82px; y:57px; width:134px; height:34px; model:["蓝框白字","深色底","浅色底"]; }
                Label { x:20px; y:110px; text:"字号"; }
                key-size-field := ComboBox { x:82px; y:102px; width:134px; height:34px; model:["中","小","大"]; }
                Label { x:20px; y:155px; text:"停留"; }
                key-duration-field := ComboBox { x:82px; y:147px; width:134px; height:34px; model:["3 秒","1 秒","2 秒","5 秒"]; }
                Label { x:20px; y:200px; text:"最多"; }
                key-rows-field := ComboBox { x:82px; y:192px; width:134px; height:34px; model:["3 条","1 条","2 条","4 条","5 条"]; }
                if root.page==6: Rectangle {
                    x:232px; y:57px; width:200px; height:169px; border-radius:6px; clip:true;
                    Image { width:100%; height:100%; source:root.key-preview(root.key-style,root.key-size,root.key-rows); }
                }
                CheckBox { x:20px; y:238px; text:"在录像左下角显示快捷键"; checked <=> root.combos; }
            }
            Rectangle {
                visible: root.page==5; x:0px; y:0px; width:parent.width; height:parent.height;
                Section { x:20px; y:20px; text:"通用设置"; }
                Label { x:20px; y:64px; text:"录制倒计时"; }
                delay-field := ComboBox { x:128px; y:56px; width:304px; height:34px; model:["立即开始","3 秒","5 秒","10 秒"]; }
                to-tray-field := CheckBox { x:20px; y:106px; text:"关闭主面板时收起到系统托盘"; }
                hide-field := CheckBox { x:20px; y:142px; text:"视频录制时自动最小化主面板，保存后恢复"; }
                updates-field := CheckBox { x:20px; y:178px; text:"启动时自动检查 GitHub 更新"; }
                Button { x:20px; y:212px; width:110px; height:32px; text:"检查更新"; clicked => {root.command(4);} }
                Button { x:140px; y:212px; width:110px; height:32px; text:"发布页面"; clicked => {root.command(5);} }
                Label { x:20px; y:247px; width:410px; text:root.update-status; overflow:elide; color:root.has-update ? #098673 : #597592; }
            }
            Rectangle {
                visible: root.page==1;
                Section { x: 20px; y: 20px; text: "音频录制"; }
                Label { x: 20px; y: 69px; text: "文件格式"; }
                formats := ComboBox { x: 128px; y: 61px; width: 304px; height: 34px; model: ["MP3","WAV · PCM 16 位","FLAC · 无损"]; }
                Label { x: 20px; y: 118px; text: "采样率"; }
                rates := ComboBox { x: 128px; y: 110px; width: 304px; height: 34px; model: ["48 000 Hz","44 100 Hz","32 000 Hz"]; }
                Label { x: 20px; y: 167px; text: "MP3 码率"; }
                bitrates := ComboBox { x: 128px; y: 159px; width: 304px; height: 34px; enabled: root.format==0; model: ["128 kbps","192 kbps","256 kbps","320 kbps"]; }
                Label { x: 20px; y: 220px; text: "仅用于独立录音。请在主面板的「声音」中选择音源。"; color: #597592; }
            }
            Rectangle {
                visible: root.page==2;
                Section { x: 20px; y: 20px; text: "全局快捷键"; }
                Label { x: 20px; y: 68px; text: "开始 / 停止"; }
                Label { x: 20px; y: 117px; text: "暂停 / 继续"; }
                Label { x: 20px; y: 166px; text: "截图"; }
                a := Shortcut { x:128px; y: 61px; width: 304px; capture(t,ctrl,alt,shift) => { return root.capture(t,ctrl,alt,shift); } }
                b := Shortcut { x:128px; y: 110px; width: 304px; capture(t,ctrl,alt,shift) => { return root.capture(t,ctrl,alt,shift); } }
                c := Shortcut { x:128px; y: 159px; width: 304px; capture(t,ctrl,alt,shift) => { return root.capture(t,ctrl,alt,shift); } }
                Label { x: 20px; y: 220px; text: "点击快捷键框后直接按下组合键，例如 Ctrl+Shift+F。"; color: #597592; }
            }
            Rectangle {
                visible: root.page==3;
                Section { x: 20px; y: 20px; text: "文件保存"; }
                Label { x:20px; y:62px; text:"保存目录"; }
                dir := LineEdit { x:102px; y:54px; width:248px; height:34px; }
                Button { x:356px; y:54px; width:76px; height:34px; text:"浏览…"; clicked => {root.command(2);} }
                Label { x:20px; y:106px; text:"命名模板"; }
                naming-field := LineEdit { x:102px; y:98px; width:330px; height:34px; }
                Label { x:20px; y:138px; text:"可用 {类型} {日期} {时间} {编号}，省略编号时自动追加"; color:#597592; }
                Label { x:20px; y:163px; width:412px; text:root.example(root.naming,root.number); overflow:elide; color:#155aab; }
                Label { x:20px; y:201px; text:"下个编号"; }
                num := LineEdit { x:102px; y:193px; width:152px; height:34px; input-type: InputType.number; }
                Button { x:264px; y:193px; width:168px; height:34px; text:"保存设置并恢复录制"; clicked => {root.command(6);} }
                Label { x:20px; y:239px; text:"恢复会扫描已保存的目录，另存新文件并保留原始数据。"; color:#597592; }
            }
        }
        Label { x:16px; y:293px; width:586px; height:22px; text: root.notice; color: #c12c39; overflow: elide; }
        HorizontalLayout {
            x: 14px; y: 316px; width:592px; height:34px; spacing: 8px;
            Button { text: "恢复默认"; clicked => {root.command(3);} }
            Rectangle {}
            Button { text: "取消"; clicked => {root.command(0);} }
            Button { text: "保存"; primary: true; clicked => {root.command(1);} }
        }
    }
}
fn windows_for_capture(failed: &[Target]) -> Vec<Target> {
    Target::enumerate()
        .unwrap_or_default()
        .into_iter()
        .filter(|win| {
            win.process_id().ok() != Some(std::process::id())
                && !failed.contains(win)
                && desktop::listed(win)
                && win
                    .title()
                    .is_ok_and(|s| !s.trim().is_empty() && s != "DesktopFencesOverlay")
        })
        .collect()
}
fn refresh(ui: &Panel, area: Option<desktop::Region>, failed: &[Target]) -> Vec<Target> {
    let mut labels = vec![SharedString::from("主显示器  ·  全屏")];
    if let Some(desktop::Region {
        area: desktop::Area(x, y, w, h),
        ..
    }) = area
    {
        labels.push(format!("选区 {w} × {h}  ({x}, {y})").into());
    }
    let list = windows_for_capture(failed);
    labels.extend(list.iter().map(|w| w.title().unwrap_or_default().into()));
    ui.set_targets(ModelRc::new(VecModel::from(labels)));
    ui.set_selected(i32::from(area.is_some()));
    list
}
// Keep the selected HWND stable when other items disappear. An invalid
// selection must never silently switch the next hotkey to full-screen capture.
fn prune(
    ui: &Panel,
    area: Option<desktop::Region>,
    windows: &RefCell<Vec<Target>>,
    failed: &[Target],
) {
    use slint::Model;
    let mut list = windows.borrow_mut();
    let offset = 1 + usize::from(area.is_some());
    let labels = ui.get_targets();
    let Some(model) = labels.as_any().downcast_ref::<VecModel<SharedString>>() else {
        return;
    };
    let mut selected = ui.get_selected();
    let mut lost = false;
    for i in (0..list.len()).rev() {
        if !failed.contains(&list[i]) && desktop::listed(&list[i]) {
            continue;
        }
        let row = offset + i;
        if selected == row as i32 {
            lost = true;
        }
        if selected > row as i32 {
            selected -= 1;
        }
        list.remove(i);
        model.remove(row);
    }
    if lost {
        selected = (offset + list.len()) as i32;
        if model.row_count() == selected as usize {
            model.push("请选择录制目标".into());
        }
        ui.set_info("窗口已不可用，请重新选择录制目标".into());
    }
    if selected != ui.get_selected() {
        ui.set_selected(selected);
    }
}
type Inputs = Vec<(String, cpal::Device)>;
fn load_mics(ui: &Panel, old: &Inputs) -> Inputs {
    let mut names = vec![
        SharedString::from("不录制麦克风"),
        "麦克风 · 系统默认".into(),
    ];
    let inputs = audio::inputs().unwrap_or_else(|e| {
        ui.set_info(format!("无法枚举麦克风 ({e})").into());
        vec![]
    });
    let sound_index = ui.get_sound_mic();
    let sound_selected = if sound_index >= 2 {
        old.get((sound_index - 2) as usize)
            .and_then(|(_, device)| {
                inputs
                    .iter()
                    .position(|(_, d)| audio::same_device(d, device))
            })
            .map_or(0, |n| n as i32 + 2)
    } else {
        sound_index.max(0)
    };
    let index = ui.get_mic();
    let mut selected = if index == 1 { 1 } else { 0 };
    for (i, (name, device)) in inputs.iter().enumerate() {
        let n = inputs[..=i].iter().filter(|(s, _)| s == name).count();
        names.push(if n > 1 {
            format!("{name} ({n})").into()
        } else {
            name.as_str().into()
        });
        if index >= 2
            && old
                .get((index - 2) as usize)
                .is_some_and(|(_, d)| audio::same_device(device, d))
        {
            selected = i as i32 + 2;
        }
    }
    if index >= 2 && selected == 0 {
        ui.set_info("原麦克风已断开，请重新选择".into());
    }
    ui.set_microphones(ModelRc::new(VecModel::from(names)));
    ui.set_mic(selected);
    ui.set_sound_mic(sound_selected);
    inputs
}
struct Job {
    restore_panel: bool,
    tx: mpsc::Sender<Action>,
    rx: mpsc::Receiver<Event>,
    handle: thread::JoinHandle<Result<(), String>>,
}
impl Job {
    fn send(&self, a: Action) {
        let _ = self.tx.send(a);
    }
}
fn minimize_for_recording(ui: &Panel) -> bool {
    if ui.window().is_minimized() || tray::hidden(ui) {
        return false;
    }
    ui.window().set_minimized(true);
    true
}
fn show_outline(ui: &Panel, selected: bool) -> bool {
    selected && !ui.get_audio_only() && !ui.window().is_minimized() && !tray::hidden(ui)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let Some(instance) = desktop::Instance::acquire()? else {
        return Ok(());
    };
    let ui = Panel::new()?;
    let windows = Rc::new(RefCell::new(refresh(&ui, None, &[])));
    let unavailable = Rc::new(RefCell::new(Vec::<Target>::new()));
    let failed = unavailable.clone();
    let inputs = Rc::new(RefCell::new(load_mics(&ui, &vec![])));
    let preview_inputs = inputs.clone();

    let list = windows.clone();
    let area = Rc::new(std::cell::Cell::new(None));
    let selected_area = area.clone();
    let monitor = std::cell::Cell::new(None);
    let outline = Rc::new(outline::Outline::new(area.clone())?);
    let border = outline.clone();
    let store = config::Store::open()?;
    let keys = Rc::new(keys::Keys::new());
    let cfg = store.get();
    let startup = ui.as_weak();
    let folder = cfg.dir.clone();
    thread::spawn(move || {
        if audio::has_pending(&folder) {
            let _ = startup.upgrade_in_event_loop(|ui| {
                if !ui.get_busy() && ui.get_info().is_empty() {
                    ui.set_info("发现中断的录制，请到「设置 → 文件保存」尝试恢复".into());
                }
            });
        }
    });
    preferences::display(&ui, &cfg);
    if let Err(e) = keys.set(cfg.keys) {
        ui.set_info(format!("快捷键未启用，{e}").into());
    }
    let selector = selector::Selector::new()?;
    selector.attach(&ui, area.clone(), windows.clone(), unavailable.clone());
    let dialog = preferences::setup(&ui, store.clone(), keys.clone())?;
    let settings = dialog.as_weak();
    let chooser = selector.dialog.as_weak();
    let prompt = prompter::setup()?;
    let prompt_clock = prompt.clone_strong();
    let prompt_close = prompt.as_weak();
    let sound = sound_menu::SoundPicker::new()?;
    let preview = Rc::new(RefCell::new(sound_menu::Preview::default()));
    let live_preview = preview.clone();
    let preview_store = store.clone();
    let popup = sound.as_weak();
    let monitor_popup = sound.as_weak();
    let exiting = Rc::new(std::cell::Cell::new(false));
    let exit_on_close = exiting.clone();
    let closing = ui.as_weak();
    let close_store = store.clone();
    ui.window().on_close_requested(move || {
        if let Some(panel) = closing.upgrade() {
            if panel.get_editing() || panel.get_picking() {
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if close_store.get().to_tray && tray::hide(&panel) {
                if let Some(d) = popup.upgrade() {
                    let _ = d.hide();
                }
                return slint::CloseRequestResponse::KeepWindowShown;
            }
            if panel.get_countdown() > 0 {
                panel.invoke_action(0);
            }
            if panel.get_busy() {
                if panel.get_recording() {
                    panel.invoke_action(0);
                }
                exit_on_close.set(true);
                return slint::CloseRequestResponse::KeepWindowShown;
            }
        }
        if let Some(d) = popup.upgrade() {
            let _ = d.hide();
        }
        if let Some(d) = settings.upgrade() {
            let _ = d.hide();
        }
        if let Some(d) = chooser.upgrade() {
            let _ = d.hide();
        }
        if let Some(d) = prompt_close.upgrade() {
            let _ = d.hide();
        }
        slint::CloseRequestResponse::HideWindow
    });
    let parent = ui.as_weak();
    let picked_area = area.clone();
    let picked_windows = windows.clone();
    let ignored = failed.clone();
    let (pick_tx, pick_rx) = mpsc::channel();
    ui.on_picked(move || {
        let Some(ui) = parent.upgrade() else { return };
        ui.set_picking(false);
        ui.set_busy(false);
        match pick_rx.try_recv() {
            Ok(Ok(Some(a))) => {
                picked_area.set(Some(a));
                picked_windows.replace(refresh(&ui, Some(a), &ignored.borrow()));
                ui.set_info("".into());
            }
            Ok(Ok(None)) => (),
            _ => ui.set_info("无法框选，请重试".into()),
        }
        desktop::restore_panel(&ui);
    });
    let shortcut_service = keys.clone();
    let job = Rc::new(RefCell::new(None::<Job>));
    let active = job.clone();
    let weak = ui.as_weak();
    let opening = Rc::new(RefCell::new(
        None::<thread::JoinHandle<std::io::Result<()>>>,
    ));
    let pending = opening.clone();
    let countdown = Rc::new(std::cell::Cell::new(None::<std::time::Instant>));
    let start_at = countdown.clone();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        if start_at.get().is_some() {
            if key == 0 {
                start_at.set(None);
                ui.set_countdown(0);
                ui.set_busy(false);
                ui.set_info("已取消倒计时".into());
            }
            return;
        }
        if ui.get_editing() || (ui.get_busy() && !ui.get_recording()) {
            return;
        }
        if key != 10 && sound.window().is_visible() {
            let _ = sound.hide();
        }
        if !sound.window().is_visible() {
            preview
                .borrow_mut()
                .poll(&sound, &ui, &inputs.borrow(), &store);
        }
        if key == 13 && !ui.get_busy() {
            let (tx, _) = mpsc::channel();
            let (events, rx) = mpsc::channel();
            let dir = store.clone();
            let handle =
                thread::spawn(move || audio::recover(dir, events).map_err(|e| e.to_string()));
            *active.borrow_mut() = Some(Job {
                tx,
                rx,
                handle,
                restore_panel: false,
            });
            ui.set_busy(true);
            ui.set_info("正在尝试恢复录制…".into());
            return;
        }
        if key == 8 || key == 9 {
            if !ui.get_busy() {
                ui.set_audio_only(key == 9);
                ui.set_info("".into());
                if key == 9 {
                    prompt.invoke_dismiss();
                    border.show(None);
                }
            }
            return;
        }
        let audio_only = ui.get_audio_only();
        if audio_only && matches!(key, 2 | 5 | 7) {
            return;
        }
        if key == 14 {
            if !audio_only {
                prompter::toggle(&prompt, &ui);
            }
            return;
        }
        if key == 10 {
            if ui.get_busy() {
                return;
            }
            let updated = load_mics(&ui, &inputs.borrow());
            inputs.replace(updated);
            if let Err(e) = sound_menu::show(&sound, &ui) {
                ui.set_info(format!("无法打开声音菜单 ({e})").into());
            } else {
                preview
                    .borrow_mut()
                    .poll(&sound, &ui, &inputs.borrow(), &store);
            }
            return;
        }
        let key = if key == 7 {
            use region_menu::Choice;
            match region_menu::show(&ui, area.get(), monitor.get()) {
                Ok(Some(Choice::Application)) => {
                    selector.open(&ui, area.get(), &windows.borrow(), &unavailable.borrow());
                    return;
                }
                Ok(Some(Choice::Draw)) => 5,
                Ok(Some(Choice::Screen(m, label))) => {
                    monitor.set(Some(m));
                    ui.set_screen_name(label.into());
                    ui.set_selected(0);
                    ui.set_info("".into());
                    border.show(None);
                    return;
                }
                Ok(Some(Choice::Region(a))) => {
                    area.set(Some(a));
                    windows.replace(refresh(&ui, Some(a), &unavailable.borrow()));
                    ui.set_info("".into());
                    return;
                }
                Ok(None) => return,
                Err(e) => {
                    ui.set_info(e.to_string().into());
                    return;
                }
            }
        } else {
            key
        };
        if key == 6 || key == 11 {
            dialog.set_page(if audio_only { 1 } else { 0 });
            let _ = shortcut_service.set(Default::default());
            preferences::show(&ui, &dialog, &store.get());
            if !ui.get_editing() {
                let _ = shortcut_service.set(store.get().keys);
            }
            return;
        }
        if key == 5 {
            border.show(None);
            ui.window().set_minimized(true);
            ui.set_busy(true);
            ui.set_picking(true);
            let parent = ui.as_weak();
            let picked = pick_tx.clone();
            thread::spawn(move || {
                let result = std::panic::catch_unwind(desktop::select)
                    .unwrap_or_else(|_| Err(std::io::Error::other("框选异常")));
                let _ = picked.send(result);
                // Wake the UI directly: background windows may throttle their timers.
                let _ = parent.upgrade_in_event_loop(|ui| ui.invoke_picked());
            });
            return;
        }
        if key == 3 {
            if opening.borrow().is_none() {
                let store = store.clone();
                *opening.borrow_mut() = Some(thread::spawn(move || {
                    store.folder().and_then(explorer::open)
                }));
            }
            return;
        }
        let delay = store.get().seconds();
        if key == 0 && !ui.get_busy() && delay > 0 {
            start_at.set(Some(std::time::Instant::now() + Duration::from_secs(delay)));
            ui.set_countdown(delay as i32);
            ui.set_busy(true);
            ui.set_info("".into());
            return;
        }
        let key = if key == 12 { 0 } else { key };
        let mut state = active.borrow_mut();
        if let Some(j) = state.as_ref() {
            match key {
                0 => {
                    j.send(Action::Stop);
                    ui.set_recording(false);
                    ui.set_info("正在保存…".into());
                }
                1 => {
                    let p = !ui.get_paused();
                    j.send(Action::Pause(p));
                    ui.set_paused(p);
                    if p {
                        ui.set_system_level(0.);
                        ui.set_mic_level(0.);
                    }
                }
                2 => j.send(Action::Photo),
                _ => (),
            }
            return;
        }
        if !audio_only {
            prompter::verify(&prompt, &ui);
            prune(&ui, area.get(), &windows, &unavailable.borrow());
        }
        let index = if audio_only { 0 } else { ui.get_selected() };
        if index < 0 {
            ui.set_info("请重新选择录制目标".into());
            return;
        }
        let offset = 1 + i32::from(area.get().is_some());
        let region = if index == 1 { area.get() } else { None };
        let crop = region.map(|r| r.area);
        let mic_index = if audio_only {
            ui.get_sound_mic()
        } else {
            ui.get_mic()
        };
        let system = if audio_only {
            ui.get_sound_system()
        } else {
            ui.get_system_audio()
        };
        let [sys_vol, mic_vol] = store.get().volumes;
        if audio_only && (!system || sys_vol == 0) && (mic_index <= 0 || mic_vol == 0) {
            ui.set_info("请在声音菜单开启至少一路声音并调高音量".into());
            return;
        }
        let mic = match mic_index {
            1 => audio::Mic::Default,
            n if n >= 2 => {
                let devices = inputs.borrow();
                let Some((_, d)) = devices.get((n - 2) as usize) else {
                    ui.set_info("请打开声音菜单重新选择麦克风".into());
                    return;
                };
                audio::Mic::Selected(d.clone())
            }
            _ => audio::Mic::Off,
        };
        let options = engine::Options {
            system,
            mic,
            encoder: ui.get_encoder(),
            monitor: if index == 0 {
                monitor.get()
            } else {
                region.map(|r| r.monitor)
            },
        };
        let target = if index < offset {
            None
        } else {
            let Some(w) = windows
                .borrow()
                .get((index - offset) as usize)
                .copied()
                .filter(desktop::restore_target)
            else {
                ui.set_info("请选择可用的录制目标".into());
                return;
            };
            Some(w)
        };
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        let photo = key == 2;
        let restore_panel =
            !photo && !audio_only && store.get().auto_hide && minimize_for_recording(&ui);
        if !audio_only {
            border.prepare(show_outline(&ui, crop.is_some()));
        }
        let cfg = store.get();
        let format = audio::Format::from_index(cfg.format);
        let dir = store.clone();
        let handle = thread::spawn(move || {
            if audio_only {
                audio::record(options.system, options.mic, format, dir, commands, events)
            } else {
                engine::run(target, crop, options, photo, dir, commands, events)
            }
            .map_err(|e| e.to_string())
        });
        *state = Some(Job {
            tx,
            rx,
            handle,
            restore_panel,
        });
        ui.set_busy(true);
        ui.set_recording(!photo);
        ui.set_paused(false);
        ui.set_elapsed("00:00:00".into());
        if audio_only {
            ui.set_usage(
                format!(
                    "{}  ·  {} Hz",
                    format.ext().to_uppercase(),
                    cfg.sample_rate()
                )
                .into(),
            );
            ui.set_info("".into());
        } else {
            ui.set_usage("准备录制".into());
            ui.set_info("正在获取画面…".into());
        }
    });
    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let active = job.clone();
    let last_check = std::cell::Cell::new(std::time::Instant::now());
    let displayed_area = std::cell::Cell::new(None);
    let tray = RefCell::new(tray::Tray::default());
    let count_in = CountIn::new()?;
    let parent = ui.as_weak();
    count_in.on_cancel(move || {
        if let Some(panel) = parent.upgrade()
            && panel.get_countdown() > 0
        {
            panel.invoke_action(0);
        }
    });
    let parent = ui.as_weak();
    count_in.window().on_close_requested(move || {
        if let Some(panel) = parent.upgrade()
            && panel.get_countdown() > 0
        {
            panel.invoke_action(0);
        }
        slint::CloseRequestResponse::HideWindow
    });
    let mut scroll_ready = false;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            let ui = weak.unwrap();
            if let Some(d) = monitor_popup.upgrade() {
                sound_menu::close_if_inactive(&d);
                live_preview
                    .borrow_mut()
                    .poll(&d, &ui, &preview_inputs.borrow(), &preview_store);
            }
            prompter::verify(&prompt_clock, &ui);
            instance.restore(&ui);
            match tray.borrow_mut().poll(&ui) {
                1 => desktop::restore_panel(&ui),
                cmd @ 2..=5 if !exiting.get() => {
                    let starting = !ui.get_busy();
                    ui.invoke_action(cmd as i32 - 2);
                    if matches!(cmd, 2 | 4) && !ui.get_busy() && tray::hidden(&ui) && starting {
                        desktop::restore_panel(&ui);
                    }
                }
                6 if !ui.get_editing() && !ui.get_picking() => {
                    if ui.get_recording() || ui.get_countdown() > 0 {
                        ui.invoke_action(0);
                    }
                    if !ui.get_busy() {
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    exiting.set(true);
                }
                _ => {}
            }
            if pending
                .borrow()
                .as_ref()
                .is_some_and(thread::JoinHandle::is_finished)
            {
                let result = pending
                    .take()
                    .unwrap()
                    .join()
                    .unwrap_or_else(|_| Err(std::io::Error::other("打开目录任务异常")));
                if let Err(e) = result {
                    ui.set_info(format!("无法打开保存目录，{e}").into());
                }
            }
            for k in keys.events.try_iter() {
                if ui.get_editing() {
                    continue;
                }
                if (!ui.get_busy() && k != 2)
                    || ui.get_recording()
                    || (k == 1 && ui.get_countdown() > 0)
                {
                    ui.invoke_action(k - 1);
                }
            }
            if let Some(deadline) = countdown.get() {
                let left = deadline.saturating_duration_since(std::time::Instant::now());
                ui.set_countdown(left.as_secs_f32().ceil() as i32);
                if left.is_zero() {
                    let _ = count_in.hide();
                    countdown.set(None);
                    ui.set_busy(false);
                    ui.invoke_action(12);
                    if !ui.get_busy() && tray::hidden(&ui) {
                        desktop::restore_panel(&ui);
                    }
                }
            }
            if ui.get_countdown() > 0 && (tray::hidden(&ui) || ui.window().is_minimized()) {
                count_in.set_seconds(ui.get_countdown());
                if !count_in.window().is_visible() {
                    let _ = count_in.show();
                }
            } else if count_in.window().is_visible() {
                let _ = count_in.hide();
            }
            if !ui.get_busy()
                && !ui.get_audio_only()
                && !ui.get_editing()
                && last_check.get().elapsed() >= Duration::from_millis(600)
            {
                last_check.set(std::time::Instant::now());
                failed.borrow_mut().retain(desktop::available);
                prune(&ui, selected_area.get(), &list, &failed.borrow());
            }
            let current = selected_area.get();
            let selected = ui.get_selected() == 1 && current.is_some() && !ui.get_picking();
            if selected && current != displayed_area.get() {
                if let Some(desktop::Region {
                    area: desktop::Area(x, y, w, h),
                    ..
                }) = current
                {
                    use slint::Model;
                    let labels = ui.get_targets();
                    if let Some(model) = labels.as_any().downcast_ref::<VecModel<SharedString>>() {
                        model.set_row_data(1, format!("选区 {w} × {h}  ({x}, {y})").into());
                    }
                }
                displayed_area.set(current);
            }
            outline.show(show_outline(&ui, selected && !ui.get_editing()).then_some(
                if !ui.get_busy() {
                    outline::Mode::Edit
                } else if ui.get_paused() {
                    outline::Mode::Pause
                } else {
                    outline::Mode::Record
                },
            ));
            let mut state = active.borrow_mut();
            let Some(j) = state.as_ref() else { return };
            let done = j.handle.is_finished();
            for event in j.rx.try_iter() {
                match event {
                    Event::Unavailable(win) => {
                        failed.borrow_mut().push(win);
                        prune(&ui, selected_area.get(), &list, &failed.borrow());
                    }
                    Event::Usage(msg) => ui.set_usage(msg.into()),
                    Event::Levels(sys, mic) => {
                        if !ui.get_paused() {
                            ui.set_system_level(sys);
                            ui.set_mic_level(mic);
                        }
                    }
                    Event::Time(s) => {
                        // 以视频已写入的时长计时，倒计时、准备和暂停都不占用读稿时间。
                        scroll_ready = !ui.get_audio_only() && prompter::ready_to_scroll(s);
                        ui.set_elapsed(
                            format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60).into(),
                        );
                    }
                    Event::Encoder(name) => ui.set_info(format!("H.264  ·  {name}").into()),
                    Event::Saved(f) => ui.set_info(
                        format!("已保存  {}", f.file_name().unwrap().to_string_lossy()).into(),
                    ),
                    Event::Notice(msg) => ui.set_info(msg.into()),
                    Event::Error(e) => ui.set_info(e.into()),
                }
            }
            prompt_clock.set_running(scroll_ready && ui.get_recording() && !ui.get_paused());
            if done {
                let finished = state.take().unwrap();
                if let Err(e) = finished
                    .handle
                    .join()
                    .unwrap_or_else(|_| Err("录制线程异常退出".into()))
                {
                    ui.set_info(e.into());
                    exiting.set(false);
                    if tray::hidden(&ui) {
                        desktop::restore_panel(&ui);
                    }
                }
                if finished.restore_panel
                    && !exiting.get()
                    && !tray::hidden(&ui)
                    && ui.window().is_minimized()
                {
                    desktop::restore_panel(&ui);
                }
                if exiting.get() {
                    let _ = slint::quit_event_loop();
                }
                scroll_ready = false;
                prompt_clock.set_running(false);
                ui.set_busy(false);
                ui.set_system_level(0.);
                ui.set_mic_level(0.);
                ui.set_recording(false);
                ui.set_paused(false);
            }
        },
    );
    ui.run()?;
    if let Some(j) = job.take() {
        j.send(Action::Stop);
        let _ = j.handle.join();
    }
    Ok(())
}

#[test]
#[ignore = "requires interactive Windows desktop and ffmpeg"]
fn record_own_panel() {
    let ui = Panel::new().unwrap();
    refresh(&ui, None, &[]);
    let devices = load_mics(&ui, &vec![]);

    if !devices.is_empty() {
        ui.set_mic(2);
        let refreshed = load_mics(&ui, &devices);
        assert!(
            ui.get_mic() >= 2
                && audio::same_device(&devices[0].1, &refreshed[ui.get_mic() as usize - 2].1)
        );
    }
    ui.show().unwrap();

    let dir = std::env::current_dir().unwrap().join("target/smoke");
    std::fs::create_dir_all(&dir).unwrap();
    let (tx, rx) = mpsc::channel();
    let (events, updates) = mpsc::channel();
    let test_store = config::Store::test(dir.clone());
    let service = Rc::new(keys::Keys::new());
    let dialog = preferences::setup(&ui, test_store.clone(), service.clone()).unwrap();
    let original = test_store.get();
    preferences::show(&ui, &dialog, &original);
    let preview = |window: &slint::Window, name: &str| {
        if let Ok(img) = window.take_snapshot() {
            let mut bytes = format!("P6\n{} {}\n255\n", img.width(), img.height()).into_bytes();
            for p in img.as_slice() {
                bytes.extend([p.r, p.g, p.b]);
            }
            std::fs::write(format!("target/{name}.ppm"), bytes).unwrap();
        }
    };
    for page in [0, 3, 4, 5, 6] {
        dialog.set_page(page);
        preview(dialog.window(), &format!("settings-{page}"));
    }
    ui.set_editing(false);
    ui.set_recording(true);
    ui.set_system_audio(true);
    ui.set_mic(1);
    ui.set_system_level(0.65);
    ui.set_mic_level(0.97);
    preview(ui.window(), "levels");
    ui.set_recording(false);
    ui.set_system_audio(false);
    ui.set_mic(0);
    ui.set_busy(true);
    ui.set_countdown(5);
    preview(ui.window(), "countdown");
    ui.set_countdown(0);
    ui.set_busy(false);
    ui.set_editing(true);
    dialog.set_page(2);
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    let pos = slint::LogicalPosition::new(340., 88.);
    let window = dialog.window();
    window.dispatch_event(WindowEvent::PointerPressed {
        position: pos,
        button: PointerEventButton::Left,
    });
    window.dispatch_event(WindowEvent::PointerReleased {
        position: pos,
        button: PointerEventButton::Left,
    });
    for key in [Key::Control, Key::Shift, Key::F18] {
        window.dispatch_event(WindowEvent::KeyPressed { text: key.into() });
    }
    for key in [Key::F18, Key::Shift, Key::Control] {
        window.dispatch_event(WindowEvent::KeyReleased { text: key.into() });
    }
    assert_eq!(dialog.get_start().as_str(), "Ctrl+Shift+F18");
    dialog.set_pause("Ctrl+Shift+F19".into());
    dialog.set_photo("Ctrl+Shift+F20".into());
    dialog.set_fps(1);
    dialog.set_resolution(1);
    dialog.set_quality(1);
    dialog.set_auto_hide(false);
    dialog.set_naming("课程_{日期}_{编号}".into());
    dialog.set_delay(2);
    dialog.set_clicks(true);
    dialog.set_combos(true);
    dialog.set_key_style(2);
    dialog.set_key_size(1);
    dialog.set_key_duration(3);
    dialog.set_key_rows(4);
    dialog.set_camera(2);
    dialog.set_cam_size(2);
    dialog.set_rate(1);
    dialog.set_bitrate(3);
    dialog.set_format(2);
    dialog.invoke_command(1);
    assert_eq!(
        (
            test_store.get().sample_rate(),
            test_store.get().kbps(),
            test_store.get().format
        ),
        (44100, 320, 2)
    );
    assert!(!ui.get_editing(), "{}", dialog.get_notice());
    let changed = test_store.get();
    assert_eq!(
        (
            changed.frames(),
            changed.seconds(),
            changed.camera,
            changed.cam_size,
            changed.quality,
            changed.resolution
        ),
        (60, 5, 2, 2, 1, 1)
    );
    assert!(!changed.auto_hide);
    assert_eq!(changed.naming, "课程_{日期}_{编号}");
    assert!(changed.clicks && changed.combos);
    assert_eq!(
        (
            changed.key_style,
            changed.key_size,
            changed.key_duration,
            changed.key_rows
        ),
        (2, 1, 3, 4)
    );
    assert_eq!(
        config::Store::test(dir.clone()).get().keys[0],
        "Ctrl+Shift+F18"
    );
    test_store.save(original).unwrap();
    preferences::display(&ui, &config::Config::default());
    let parent = ui.as_weak();
    let child = dialog.as_weak();
    let sel = selector::Selector::new().unwrap();
    let chosen = Rc::new(RefCell::new(Vec::new()));
    sel.attach(&ui, Default::default(), chosen.clone(), Default::default());
    let (source_tx, source_rx) = mpsc::channel();
    let (preview, stats) = mpsc::channel();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(500));
        let win = Target::enumerate()
            .unwrap()
            .into_iter()
            .find(|w| {
                w.process_id().ok() == Some(std::process::id())
                    && w.title().unwrap_or_default() == "轻录屏"
            })
            .ok_or("no panel")?;
        let (forward, incoming) = mpsc::channel();
        let events_copy = events.clone();
        let relay = thread::spawn(move || {
            for e in incoming {
                if let Event::Usage(ref u) = e {
                    let _ = preview.send(u.clone());
                }
                events_copy.send(e).unwrap();
            }
        });
        let result = engine::run(
            Some(win),
            Some(desktop::Area(1, 31, 466, 123)),
            engine::Options::default(),
            false,
            config::Store::test(dir.clone()),
            rx,
            forward,
        )
        .map_err(|e| e.to_string());
        relay.join().unwrap();
        slint::invoke_from_event_loop(move || {
            child.unwrap().set_page(1);
            preferences::show(
                &parent.unwrap(),
                &child.unwrap(),
                &config::Config::default(),
            )
        })
        .unwrap();
        thread::sleep(Duration::from_millis(700));
        let settings = Target::enumerate()
            .unwrap()
            .into_iter()
            .find(|w| {
                w.process_id().ok() == Some(std::process::id())
                    && w.title().unwrap_or_default() == "轻录屏设置"
            })
            .ok_or("no settings")?;
        let (_post, receive) = mpsc::channel();
        engine::run(
            Some(settings),
            None,
            engine::Options::default(),
            true,
            config::Store::test(dir.clone()),
            receive,
            events.clone(),
        )
        .map_err(|e| e.to_string())?;
        source_tx.send((win, settings)).unwrap();
        thread::sleep(Duration::from_millis(850));
        let chooser = Target::enumerate()
            .unwrap()
            .into_iter()
            .find(|w| {
                w.process_id().ok() == Some(std::process::id())
                    && w.title().unwrap_or_default() == "选择录制目标"
            })
            .ok_or("no picker")?;
        let (_tx, rx) = mpsc::channel();
        engine::run(
            Some(chooser),
            None,
            engine::Options::default(),
            true,
            config::Store::test(dir),
            rx,
            events,
        )
        .map_err(|e| e.to_string())?;
        thread::sleep(Duration::from_millis(1150));
        slint::invoke_from_event_loop(|| slint::quit_event_loop().unwrap()).unwrap();
        result
    });
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    let tick = std::cell::Cell::new(0);
    let test_region = desktop::Region {
        monitor: windows_capture::monitor::Monitor::primary().unwrap(),
        area: desktop::Area(30, 30, 220, 130),
    };
    let test_area = Rc::new(std::cell::Cell::new(Some(test_region)));
    let test_frame = outline::Outline::new(test_area.clone()).unwrap();
    let verified = Rc::new(std::cell::Cell::new(false));
    let restored = verified.clone();
    let picker = sound_menu::SoundPicker::new().unwrap();
    let meters = RefCell::new(sound_menu::Preview::default());
    let temp = tempfile::tempdir().unwrap();
    let meter_store = config::Store::test(temp.path().into());
    let stage = std::cell::Cell::new(0);
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(100),
        move || {
            use slint::Model;
            if let Ok((a, b)) = source_rx.try_recv() {
                sel.preview_test(a, b);
                stage.set(1);
            }
            if stage.get() > 0 {
                let rows = sel.dialog.get_rows();
                if stage.get() == 13 {
                    assert!(rows.row_data(0).unwrap().ready && rows.row_data(1).unwrap().ready);
                    sel.dialog.set_scroll(-360.);
                }
                if stage.get() == 18 {
                    assert!(rows.row_data(6).unwrap().ready && !rows.row_data(0).unwrap().ready);
                    sel.dialog.invoke_choose(6);
                }
                stage.set(stage.get() + 1);
            }
            let i = tick.get() + 1;
            tick.set(i);
            let ui = weak.unwrap();
            match i {
                1 => {
                    test_frame.show(Some(outline::Mode::Edit));
                    assert!(test_frame.visible());
                    let panel = Target::enumerate()
                        .unwrap()
                        .into_iter()
                        .find(|w| {
                            w.process_id().ok() == Some(std::process::id())
                                && w.title().unwrap_or_default() == "轻录屏"
                        })
                        .unwrap();
                    assert!(desktop::available(&panel));
                    let simulated = RefCell::new(vec![panel]);
                    ui.set_targets(ModelRc::new(VecModel::from(vec![
                        "全屏".into(),
                        "测试窗口".into(),
                    ])));
                    ui.set_selected(1);
                    prune(&ui, None, &simulated, &[panel]);
                    assert!(simulated.borrow().is_empty());
                    assert_eq!(ui.get_selected(), 1);
                    assert_eq!(
                        slint::Model::row_data(&ui.get_targets(), 1)
                            .unwrap()
                            .as_str(),
                        "请选择录制目标"
                    );
                    refresh(&ui, None, &[]);
                    ui.set_info("".into());
                    assert!(minimize_for_recording(&ui));
                    assert!(!desktop::available(&panel));
                    assert!(desktop::listed(&panel));
                }
                2 => {
                    test_frame.show(show_outline(&ui, true).then_some(outline::Mode::Edit));
                    assert!(!test_frame.visible());
                    assert!(!minimize_for_recording(&ui));
                    test_frame.prepare(show_outline(&ui, true));
                    assert!(!test_frame.visible());
                    let mut test_tray = tray::Tray::default();
                    test_tray.poll(&ui);
                    assert!(tray::hide(&ui));
                    assert!(tray::hidden(&ui));
                    desktop::restore_panel(&ui);
                    assert!(!tray::hidden(&ui));
                }
                3 => {
                    test_frame.show(show_outline(&ui, true).then_some(outline::Mode::Edit));
                    assert!(test_frame.visible());
                    assert_eq!(test_area.get(), Some(test_region));
                    test_frame.show(None);
                    restored.set(true);
                    sound_menu::show(&picker, &ui).unwrap();
                    meters
                        .borrow_mut()
                        .poll(&picker, &ui, &devices, &meter_store);
                }
                _ => (),
            }
            for u in stats.try_iter() {
                ui.set_usage(u.into());
            }
            match i {
                4 => {
                    assert!(
                        picker.get_echo_cancel()
                            && picker.get_noise_suppression()
                            && !picker.get_auto_gain()
                    );
                    for i in 0..3 {
                        let h = picker
                            .window()
                            .size()
                            .to_logical(picker.window().scale_factor())
                            .height;
                        let position = slint::LogicalPosition::new(266., h - 85. + 31. * i as f32);
                        picker.window().dispatch_event(WindowEvent::PointerPressed {
                            position,
                            button: PointerEventButton::Left,
                        });
                        picker
                            .window()
                            .dispatch_event(WindowEvent::PointerReleased {
                                position,
                                button: PointerEventButton::Left,
                            });
                    }
                    picker.set_system_volume(75.);
                    picker.set_mic_volume(110.);
                    sound_menu::test_sequence(&picker);
                    meters
                        .borrow_mut()
                        .poll(&picker, &ui, &devices, &meter_store);
                    assert_eq!(meter_store.get().volumes, [75, 110]);
                    ui.set_audio_only(true);
                    sound_menu::show(&picker, &ui).unwrap();
                    meters
                        .borrow_mut()
                        .poll(&picker, &ui, &devices, &meter_store);
                    assert!(ui.get_sound_system());
                    assert_eq!(ui.get_sound_mic(), 0);
                    assert!(!show_outline(&ui, true));
                }
                6 => {
                    meters
                        .borrow_mut()
                        .poll(&picker, &ui, &devices, &meter_store);
                    assert!(
                        !picker.get_echo_cancel()
                            && !picker.get_noise_suppression()
                            && picker.get_auto_gain()
                    );
                    picker.set_echo_cancel(true);
                    picker.set_noise_suppression(true);
                    picker.set_auto_gain(false);
                    assert_eq!(picker.get_system_volume(), 75.);
                    sound_menu::test_sequence(&picker);
                    meters
                        .borrow_mut()
                        .poll(&picker, &ui, &devices, &meter_store);
                }
                13 => ui.set_audio_only(false),
                10 | 16 | 36 => {
                    tx.send(Action::Photo).ok();
                }
                20 => {
                    tx.send(Action::Pause(true)).ok();
                    ui.set_paused(true);
                }
                30 => {
                    tx.send(Action::Pause(false)).ok();
                    ui.set_paused(false);
                }
                45 => {
                    tx.send(Action::Stop).ok();
                }
                _ => (),
            }
            if i > 17 {
                ui.set_recording(true);
                ui.set_busy(true);
                ui.set_elapsed(format!("00:00:0{}", i / 10).into());
            }
        },
    );
    slint::Timer::single_shot(Duration::from_secs(10), || {
        slint::quit_event_loop().unwrap()
    });
    slint::run_event_loop().unwrap();
    handle.join().unwrap().unwrap();
    let mut saved = 0;
    for e in updates.try_iter() {
        match e {
            Event::Saved(p) => {
                println!("{}", p.display());
                saved += 1
            }
            Event::Encoder(name) => println!("使用编码器 {name}"),
            Event::Error(e) => panic!("{e}"),
            _ => (),
        }
    }

    assert!(verified.get());
    assert_eq!(saved, 6);
    assert_eq!(chosen.borrow().len(), 1);
}

#[test]
#[ignore = "interactive desktop inventory"]
fn inspect_targets() {
    let list = windows_for_capture(&[]);
    for name in ["chrome", "antigravity", "wolai", "deskbox"] {
        let matches: Vec<_> = list
            .iter()
            .filter(|w| {
                w.process_name()
                    .unwrap_or_default()
                    .to_lowercase()
                    .trim_end_matches(".exe")
                    == name
            })
            .collect();
        println!(
            "{name}: {} listed, {} minimized",
            matches.len(),
            matches.iter().filter(|w| desktop::minimized(w)).count()
        );
    }
}
