use serde::{Deserialize, Serialize};
use vigem_rust::X360Button;

pub trait Choice: Copy + Eq + 'static {
    const ALL: &'static [Self];
    fn label(self) -> &'static str;
}

// Stable operation names in config.json, independent of localized labels and hotkeys.
macro_rules! choices {
    ($name:ident,$value:ty, $($id:ident => $label:literal, $code:expr;)+) => {
        #[derive(Debug,Clone,Copy,PartialEq,Eq,Serialize,Deserialize)]
        #[serde(rename_all="snake_case")]
        pub enum $name { $($id,)+ }
        impl Choice for $name {
            const ALL:&'static [Self]=&[$(Self::$id,)+];
            fn label(self)->&'static str{match self{$(Self::$id=>$label,)+}}
        }
        impl $name {
            pub fn code(self)->$value{match self{$(Self::$id=>$code,)+}}
        }
    }
}

choices!(Nvidia,&'static str,
    Record=>"Начать / остановить запись","ManualHKey";
    SaveReplay=>"Сохранить повтор","DVRHKey";
    Replay=>"Включить / выключить повтор","IRToggleHKey";
    Screenshot=>"Снимок экрана","ScreenshotHKey";
    Overlay=>"Открыть / закрыть оверлей","GFEOverlayHKeyV2";
    Stats=>"Показать / скрыть статистику","PMOCOverlayHKey";
    StatsMode=>"Сменить режим статистики","PMOCOverlayCycleHKey";
    Mic=>"Переключить микрофон","MicToggleHKey";
);
choices!(GameBar,&'static str,
    Overlay=>"Открыть / закрыть Game Bar","Win+G";
    Record=>"Начать / остановить запись","Win+Alt+R";
    Clip=>"Сохранить последний клип","Win+Alt+G";
    Screenshot=>"Снимок экрана","Win+Alt+PrintScreen";
    Mic=>"Микрофон при записи","Win+Alt+M";
);
choices!(Discord,&'static str,
    Mute=>"Вкл. / выкл. микрофон","user-panel-mute";
    SmartShare=>"Стрим · игра или выбор источника","rtc-stream";
    Share=>"Демонстрация · выбрать источник","rtc-stream";
    StopShare=>"Остановить демонстрацию","rtc-stream";
    Overlay=>"Открыть / закрыть оверлей","";
    Deafen=>"Вкл. / выкл. звук и микрофон","user-panel-deafen";
);
choices!(Media,&'static str,
    PlayPause=>"Воспроизведение / пауза","MediaPlayPause";
    Next=>"Следующий трек","MediaNext";
    Previous=>"Предыдущий трек","MediaPrev";
    Stop=>"Остановить","MediaStop";
    Louder=>"Увеличить громкость","VolumeUp";
    Quieter=>"Уменьшить громкость","VolumeDown";
    Mute=>"Включить / выключить звук","VolumeMute";
);
choices!(XboxKey,X360Button,
    A=>"A",X360Button::A;
    B=>"B",X360Button::B;
    X=>"X",X360Button::X;
    Y=>"Y",X360Button::Y;
    Lb=>"LB",X360Button::LEFT_SHOULDER;
    Rb=>"RB",X360Button::RIGHT_SHOULDER;
    L3=>"Нажатие левого стика",X360Button::LEFT_THUMB;
    R3=>"Нажатие правого стика",X360Button::RIGHT_THUMB;
    Up=>"Крестовина вверх",X360Button::DPAD_UP;
    Down=>"Крестовина вниз",X360Button::DPAD_DOWN;
    Left=>"Крестовина влево",X360Button::DPAD_LEFT;
    Right=>"Крестовина вправо",X360Button::DPAD_RIGHT;
    View=>"View",X360Button::BACK;
    Menu=>"Menu",X360Button::START;
    Guide=>"Home",X360Button::GUIDE;
);

choices!(Direct,&'static str,
    Record=>"Начать / остановить запись","toggle_recording";
    SaveReplay=>"Сохранить повтор","save_instant_replay";
    Replay=>"Включить / выключить повтор","toggle_instant_replay";
    Screenshot=>"Снимок в галерею NVIDIA","capture_screenshot";
    Stats=>"Показать / скрыть статистику","stats";
    Highlights=>"Включить / выключить Highlights","toggle_highlights";
    Start=>"Начать запись","toggle_recording";
    Stop=>"Остановить и сохранить запись","toggle_recording";
    ReplayOn=>"Включить повтор","toggle_instant_replay";
    ReplayOff=>"Выключить повтор","toggle_instant_replay";
);
