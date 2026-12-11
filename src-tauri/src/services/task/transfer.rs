use super::context::{TaskCtx, TransferCounts};
use crate::error::AppError;
use crate::models::{TaskEventItem, TaskFailure, TaskNotice};

/// 导出 / 导入 / 位图计数的主体报进度的出口。任务里是 `TaskProgressReporter` /
/// `ChunkProgressReporter`（经 `TaskEventSink` 发事件）；直接驱动主体的 e2e 传 `()` 不报。
///
/// 不用 `AsyncFnMut` 闭包：那样的 future 过不了 `spawn` 的 `Send` 检查
/// （高阶生命周期上的 Send 推不出来），trait 方法上能把 `+ Send` 写明。
pub trait ReportProgress {
    fn report(&mut self, counts: TransferCounts) -> impl std::future::Future<Output = ()> + Send;
}

impl ReportProgress for () {
    async fn report(&mut self, _counts: TransferCounts) {}
}

pub(super) struct TaskProgressReporter<'a>(pub(super) &'a TaskCtx);

impl ReportProgress for TaskProgressReporter<'_> {
    async fn report(&mut self, counts: TransferCounts) {
        self.0.report(counts, vec![]).await;
    }
}

/// 计数加上第一条失败的原因（进完成摘要）。「已跳过」是第三态，与批量 TTL 的「未变更」
/// 同一个建模（`doc/backend/tasks.md`「导出与导入：已跳过是第三态」）。
#[derive(Default, Debug)]
pub(super) struct TransferTally {
    pub(super) counts: TransferCounts,
    pub(super) first_failure: Option<TaskFailure>,
}

impl TransferTally {
    pub(super) fn succeed(&mut self) {
        self.counts.succeed();
    }

    /// 第三态：既不是成功也不是失败，只加 `processed`。
    pub(super) fn skip(&mut self) {
        self.counts.skip();
    }

    pub(super) fn fail(&mut self, summary: impl FnOnce() -> TaskFailure) {
        self.counts.fail();
        if self.first_failure.is_none() {
            self.first_failure = Some(summary());
        }
    }
}

/// 导出 / 导入跑完的结局。任务外壳（`finish_transfer_task`）据此发事件；
/// 直接驱动主体的 e2e 看它。
#[derive(Debug)]
pub enum TransferEnd {
    Completed {
        counts: TransferCounts,
        first_failure: Option<TaskFailure>,
    },
    Cancelled(TransferCounts),
    Failed(AppError),
}

pub(super) async fn finish_transfer_task(
    ctx: &TaskCtx,
    end: TransferEnd,
    notice: Option<TaskNotice>,
    path: String,
) {
    match end {
        TransferEnd::Cancelled(_) => ctx.emit_cancelled().await,
        TransferEnd::Failed(error) => ctx.fail(&error).await,
        TransferEnd::Completed { .. } => {
            ctx.finish(notice, vec![TaskEventItem::File { path }]).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TransferTally;
    use crate::models::{FailureReason, TaskFailure};
    use crate::services::task::context::TransferCounts;
    use crate::services::task::test_support::raw;

    fn at_line(line: u64, reason: FailureReason) -> TaskFailure {
        TaskFailure {
            line: Some(line),
            bytes: None,
            reason,
        }
    }

    #[test]
    fn transfer_tally_counts_skips_as_neither_success_nor_failure_and_keeps_the_first_reason() {
        let mut tally = TransferTally::default();
        tally.succeed();
        tally.skip();
        tally.fail(|| at_line(1, raw("first")));
        tally.fail(|| at_line(2, raw("second")));
        tally.skip();

        assert_eq!(
            tally.counts,
            TransferCounts {
                processed: 5,
                succeeded: 1,
                failed: 2
            }
        );
        assert_eq!(tally.counts.skipped(), 2);
        assert_eq!(tally.first_failure, Some(at_line(1, raw("first"))));
    }
}
