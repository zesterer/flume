#![cfg(all(feature = "async", not(target_os = "unknown")))]

use flume::Receiver;
use std::future::Future;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::time::Duration;

struct Noop;
impl Wake for Noop {
    fn wake(self: Arc<Self>) {}
}

struct Reenter(Receiver<u32>);
impl Wake for Reenter {
    fn wake(self: Arc<Self>) {
        // A waker is allowed to touch the channel again. If the channel
        // invokes it while holding the channel lock, this re-enters the lock.
        let _ = self.0.try_recv();
    }
}

#[test]
fn dropping_woken_recv_fut_does_not_deadlock_with_reentrant_waker() {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (tx, rx) = flume::unbounded::<u32>();
        let noop = Waker::from(Arc::new(Noop));
        let reenter = Waker::from(Arc::new(Reenter(rx.clone())));

        // Park 8 receivers. Only the last one re-enters the channel when woken.
        let mut futs: Vec<_> = (0..8).map(|_| Box::pin(rx.recv_async())).collect();
        let wakers: Vec<Waker> = (0..8)
            .map(|i| {
                if i == 7 {
                    reenter.clone()
                } else {
                    noop.clone()
                }
            })
            .collect();
        for (f, w) in futs.iter_mut().zip(&wakers) {
            assert!(f.as_mut().poll(&mut Context::from_waker(w)).is_pending());
        }

        tx.send(1).unwrap();
        tx.send(2).unwrap();

        // Receiver 0 takes message 1, then is dropped while message 2 is
        // still queued. Its reset_hook() wakes the remaining receivers.
        match futs[0].as_mut().poll(&mut Context::from_waker(&wakers[0])) {
            Poll::Ready(Ok(1)) => {}
            other => panic!("unexpected first receive: {:?}", other),
        }
        drop(futs.remove(0));

        done_tx.send(()).unwrap();
    });

    done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("dropping a woken RecvFut deadlocked");
}

#[test]
fn sending_to_reentrant_waker_does_not_deadlock() {
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (tx, rx) = flume::unbounded::<u32>();
        let noop = Waker::from(Arc::new(Noop));
        let reenter = Waker::from(Arc::new(Reenter(rx.clone())));

        let mut f0 = Box::pin(rx.recv_async());
        let mut f1 = Box::pin(rx.recv_async());
        assert!(f0
            .as_mut()
            .poll(&mut Context::from_waker(&noop))
            .is_pending());
        assert!(f1
            .as_mut()
            .poll(&mut Context::from_waker(&reenter))
            .is_pending());

        tx.send(1).unwrap();
        tx.send(2).unwrap();
        done_tx.send(()).unwrap();
    });

    done_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("sending to a reentrant waker deadlocked");
}
