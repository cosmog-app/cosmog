use std::sync::Mutex;

use tokio::sync::Semaphore;

/// Permits still held when the limit was lowered are owed, and dropped as they come back.
pub(super) struct ResizableSemaphore {
    sem: Semaphore,
    state: Mutex<Limit>,
}

struct Limit {
    target: usize,
    owed: usize,
}

impl ResizableSemaphore {
    pub(super) fn new(n: usize) -> Self {
        let n = n.max(1);
        Self {
            sem: Semaphore::new(n),
            state: Mutex::new(Limit { target: n, owed: 0 }),
        }
    }

    pub(super) async fn acquire(&self) -> Result<tokio::sync::SemaphorePermit<'_>, tokio::sync::AcquireError> {
        loop {
            let permit = self.sem.acquire().await?;
            let mut st = self.state.lock().unwrap();
            if st.owed == 0 {
                return Ok(permit);
            }
            st.owed -= 1;
            permit.forget();
        }
    }

    #[cfg(test)]
    pub(super) fn available(&self) -> usize {
        self.sem.available_permits()
    }

    pub(super) fn resize(&self, new_size: usize) {
        let new_size = new_size.max(1);
        let mut st = self.state.lock().unwrap();
        if new_size > st.target {
            let grow = new_size - st.target;
            let forgiven = grow.min(st.owed);
            st.owed -= forgiven;
            self.sem.add_permits(grow - forgiven);
        } else {
            for _ in new_size..st.target {
                match self.sem.try_acquire() {
                    Ok(permit) => permit.forget(),
                    Err(_) => st.owed += 1,
                }
            }
        }
        st.target = new_size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn resize_down_then_up_never_exceeds_limit() {
        let sem = ResizableSemaphore::new(4);
        let p1 = sem.acquire().await.unwrap();
        let p2 = sem.acquire().await.unwrap();
        let p3 = sem.acquire().await.unwrap();
        let p4 = sem.acquire().await.unwrap();
        assert_eq!(sem.available(), 0);

        // All permits in flight: the two to remove are owed.
        sem.resize(2);
        assert_eq!(sem.state.lock().unwrap().owed, 2);

        drop((p1, p2, p3, p4));
        // Permits are back; resize-up must not add any on top of them.
        sem.resize(4);
        assert_eq!(sem.available(), 4);

        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(sem.acquire().await.unwrap());
        }
        assert!(
            sem.sem.try_acquire().is_err(),
            "capacity exceeded the limit after resize down+up"
        );

        drop(held);
        sem.resize(2);
        assert_eq!(sem.available(), 2);
    }

    #[tokio::test]
    async fn lowering_a_busy_limit_applies_as_transfers_finish() {
        let sem = ResizableSemaphore::new(4);
        let mut held = Vec::new();
        for _ in 0..4 {
            held.push(sem.acquire().await.unwrap());
        }
        sem.resize(1);
        drop(held);

        let mut running = Vec::new();
        while let Ok(p) = tokio::time::timeout(std::time::Duration::from_millis(50), sem.acquire()).await {
            running.push(p.unwrap());
        }
        assert_eq!(running.len(), 1, "limit set to 1, but this many ran at once");
    }
}
