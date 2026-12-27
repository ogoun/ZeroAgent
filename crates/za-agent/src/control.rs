//! Управление run внутри процесса (D26): пауза и отмена — флаги `watch`, они не
//! теряются и повтор безвреден. Ввод пользователя (D25) и поправка (D36) пишутся в
//! журнал (`turn.input`, `control.requested`) и попадают в цикл только через эффект
//! `boundary` (D9); ввод `interrupt` дополнительно будит цикл сигналом.

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::json;
use za_protocol::{Actor, EventKind, NewEvent, RunId, Seq};
use za_store::{ProjectStore, StoreError};

use crate::turn::{SignalTx, Signals, signal_channel};

/// Принимающая сторона управления: её забирает цикл (`start_run`).
#[derive(Debug)]
pub struct ControlRx {
    pub(crate) sig: Signals,
}

impl ControlRx {
    pub fn signals(&mut self) -> &mut Signals {
        &mut self.sig
    }

    /// Снимает применённую паузу: следующая `RunControl::pause` в том же процессе
    /// снова останавливает run (resume, задача 15).
    pub fn clear_pause(&mut self) {
        self.sig.clear_pause();
    }
}

/// Режим ввода пользователя (D25, CORE-103).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    /// Сообщение берёт ближайшая граница шага.
    Queue,
    /// Сигнал обрывает текущий стрим модели; не начатые вызовы пакета не начинаются.
    Interrupt,
}

/// Пишет `turn.input {text, mode}` (actor user, D8). Сигнала не шлёт: его шлёт
/// [`RunControl::input`] при [`InputMode::Interrupt`].
pub async fn submit_input(
    store: &ProjectStore,
    run: RunId,
    text: &str,
    mode: InputMode,
) -> Result<Seq, StoreError> {
    store
        .record_input(NewEvent {
            run_id: run,
            parent_seq: None,
            actor: Actor::User,
            kind: EventKind::TurnInput,
            payload: json!({ "text": text, "mode": mode }),
            tainted: false,
        })
        .await
}

/// Управляющая сторона run; клонируется дёшево.
#[derive(Clone)]
pub struct RunControl {
    tx: SignalTx,
    store: ProjectStore,
    run: RunId,
}

impl fmt::Debug for RunControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RunControl")
            .field("run", &self.run)
            .field("tx", &self.tx)
            .finish_non_exhaustive()
    }
}

impl RunControl {
    /// Selected policy for the next local tool batch, if this run supports it.
    pub fn task_mode(&self) -> Option<za_protocol::RunMode> {
        *self.tx.task_mode.borrow()
    }

    /// Called by the interactive owner controller only after its audit commit.
    pub fn apply_task_mode(&self, mode: za_protocol::RunMode) -> bool {
        self.tx.task_mode.send_if_modified(|current| {
            if current.is_none() || !mode.is_task_mode() {
                return false;
            }
            *current = Some(mode);
            true
        })
    }

    pub(crate) fn enable_corrections(&self, parent: &crate::turn::Signals) {
        parent.enable_corrections(self.run, self.tx.weak_input());
    }

    pub fn can_correct(&self, id: RunId) -> bool {
        self.tx.worker_input(id).is_some()
    }

    pub async fn correct_worker(
        &self,
        child: RunId,
        generation: u64,
        note: String,
        mode: InputMode,
    ) -> Result<za_store::StopRequest, StoreError> {
        let tx = self
            .tx
            .worker_input(child)
            .ok_or(StoreError::Bus("исполнитель не принимает уточнения"))?;
        let interrupt = mode == InputMode::Interrupt;
        let request = self
            .store
            .request_worker_correction(self.run, child, generation, note, interrupt)
            .await?;
        if interrupt {
            let _ = tx.try_send(());
        }
        Ok(request)
    }

    /// Цикл родителя принимает команды адресно до опроса следующего шага.
    /// Исполнитель уже зарегистрирован, когда начинается запрос к памяти.
    pub async fn control_worker(
        &self,
        child: RunId,
        generation: u64,
        action: za_store::StopAction,
    ) -> Result<za_store::StopRequest, StoreError> {
        let notify = self
            .tx
            .worker_control(child)
            .ok_or(StoreError::Bus("исполнитель уже недоступен"))?;
        let request = self
            .store
            .request_worker_control(self.run, child, generation, action)
            .await?;
        notify(action);
        Ok(request)
    }

    /// Пауза с клавиатуры или из локального интерфейса. Запрос уже зафиксирован
    /// в журнале с выбранной надёжностью, когда цикл получает сигнал.
    pub async fn request_interactive_pause(&self) -> Result<za_store::StopRequest, StoreError> {
        let request = self.store.request_interactive_pause(self.run).await?;
        self.pause();
        Ok(request)
    }

    /// Явная команда оператора. Будим цикл только после фиксации в журнале.
    /// Внутренние сигналы потомкам и закрытие канала не являются командами пользователя.
    pub async fn request_stop(
        &self,
        action: za_store::StopAction,
    ) -> Result<za_store::StopRequest, StoreError> {
        let request = self.store.request_active_stop(self.run, action).await?;
        match action {
            za_store::StopAction::Pause => self.pause(),
            za_store::StopAction::Cancel => self.cancel(),
            za_store::StopAction::Resume | za_store::StopAction::Correct => {
                return Err(StoreError::Bus("нужен идентификатор исполнителя"));
            }
        }
        Ok(request)
    }

    /// Пауза (D26): цикл применяет её на ближайшей границе, во время стрима или пакета.
    pub fn pause(&self) {
        self.tx.pause();
    }

    /// Отмена (D26): стрим и идущие инструменты бросаются, run — `cancelled`.
    pub fn cancel(&self) {
        self.tx.cancel();
    }

    /// Ввод пользователя (D25): `turn.input` в журнал; при [`InputMode::Interrupt`] —
    /// ещё и сигнал циклу (после записи: граница, которую он вызовет, уже видит ввод).
    pub async fn input(&self, text: &str, mode: InputMode) -> Result<Seq, StoreError> {
        let seq = submit_input(&self.store, self.run, text, mode).await?;
        if mode == InputMode::Interrupt {
            self.tx.input();
        }
        Ok(seq)
    }

    /// Поправка (D23, D36): `control.requested {action: "correct", note, command}`
    /// (actor user). `command` генерируется до записи и возвращается вызывающему;
    /// цикл применяет поправку на ближайшей границе и пишет `control.applied` с тем же
    /// `command`.
    pub async fn correct(&self, note: &str) -> Result<(Seq, String), StoreError> {
        self.correct_with_mode(note, InputMode::Queue).await
    }

    /// Поправка с выбором момента применения (SWM-064). Сигнал разрешён
    /// только после записи команды, чтобы граница уже видела её в журнале.
    pub async fn correct_with_mode(
        &self,
        note: &str,
        mode: InputMode,
    ) -> Result<(Seq, String), StoreError> {
        let (seq, request) = self
            .store
            .request_top_correction(self.run, note.to_owned(), mode == InputMode::Interrupt)
            .await?;
        if mode == InputMode::Interrupt {
            self.tx.input();
        }
        Ok((seq, request.command))
    }

    /// Run, которым управляет.
    pub fn run_id(&self) -> RunId {
        self.run
    }

    /// Журнал проекта run.
    pub fn store(&self) -> &ProjectStore {
        &self.store
    }
}

/// Канал управления run.
pub fn control_channel(store: ProjectStore, run: RunId) -> (RunControl, ControlRx) {
    let (tx, sig) = signal_channel();
    (RunControl { tx, store, run }, ControlRx { sig })
}
