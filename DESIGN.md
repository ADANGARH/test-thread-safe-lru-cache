# Design Document — Thread-Safe LRU Cache

## Data Structures

The cache is built from two core data structures that together provide O(1)
average-case performance for both `get` and `put`:

1. **HashMap (`HashMap<K, usize>`)** — maps each key to an index in the node
   slab, giving O(1) lookups.
2. **Slab-allocated doubly-linked list (`Vec<Option<Node<K, V>>>`)** — maintains
   LRU ordering. The head of the list is the most recently used entry; the tail
   is the least recently used. A free-list (`Vec<usize>`) tracks vacant slots
   so that removed entries can be reused without reallocating.

Each `Node` stores the key, the value, and `Option<usize>` indices for its
previous and next neighbours in the list.

### Why a slab instead of heap-allocated nodes?

Using a `Vec`-backed slab avoids per-node heap allocations, keeps data
cache-friendly, and stays within safe Rust (no raw pointers or `unsafe` blocks).

## Synchronization Strategy

The entire inner cache state is wrapped in a single `Mutex<LruCacheInner<K, V>>`.
The mutex is held only for the duration of a single `get` or `put` call, so the
critical section is short and bounded.

```
ThreadSafeLruCache
 └── Arc<Mutex<LruCacheInner<K, V>>>
        ├── HashMap<K, usize>
        ├── Vec<Option<Node<K, V>>>   (slab)
        ├── Vec<usize>                (free list)
        ├── head / tail indices
        └── capacity
```

`Arc` enables cheap cloning so any number of threads can hold a handle to the
same cache.

### Why Mutex rather than RwLock?

A `RwLock` would allow multiple concurrent readers and could seem appealing.
However, `get` is **not** a read-only operation — it must update the linked
list to move the accessed node to the head. This means every `get` is
effectively a write, and an `RwLock` would not provide any concurrency benefit
because every call still needs exclusive access. A `Mutex` is simpler, has lower
overhead, and avoids the reader-starvation or writer-starvation pitfalls of
`RwLock`.

## How LRU Ordering Is Maintained Under Concurrency

- On **`get(key)`**: the matching node is detached from its current position in
  the linked list and re-linked at the head (most-recently-used end). The
  mutex serialises this update, so two concurrent gets touching the same node
  never leave the list in an inconsistent state.
- On **`put(key, value)`**:
  - *Key exists*: the node's value is updated in place and the node is moved to
    the head.
  - *Key is new*: if the cache is at capacity, the tail node (least recently
    used) is removed and its slab slot recycled. Then a new node is allocated
    and placed at the head.

Because all list mutations occur while the mutex is held, the ordering invariant
(head = MRU, tail = LRU) is always consistent.

## Trade-offs

| Dimension          | Choice made                          | Alternative              | Rationale                                                                                      |
|--------------------|--------------------------------------|--------------------------|------------------------------------------------------------------------------------------------|
| Locking granularity | Single `Mutex`                       | Sharded / fine-grained   | Simplicity and correctness. A single lock has no deadlock risk and the critical section is O(1).|
| Read vs. Write lock | `Mutex` (exclusive)                  | `RwLock`                 | `get` mutates the list, so `RwLock` adds overhead with no extra concurrency.                   |
| Node storage        | `Vec`-backed slab + free list        | `Box`-based linked list  | Safe Rust, better cache locality, no `unsafe`.                                                 |
| Value cloning       | `V: Clone` returned from `get`       | Return `MutexGuard` ref  | Keeps the lock held for the shortest time; callers don't block each other.                     |

## Known Limitations

1. **Global lock** — only one thread can execute a cache operation at a time.
   Under extreme write-heavy workloads with many cores, this can become a
   bottleneck.
2. **Value cloning** — `get` clones the value so the lock can be released
   immediately. For large values this adds overhead; wrapping values in `Arc`
   is a practical mitigation.
3. **No TTL / expiry** — entries are only evicted by the LRU policy, not by
   age. Adding time-based expiry would be a natural extension.
4. **No async support** — the current implementation uses blocking `Mutex`.
   For async runtimes a `tokio::sync::Mutex` variant would be needed.
5. **Slab fragmentation** — although the free list recycles slots, the backing
   `Vec` never shrinks. In practice this is bounded by `capacity`, so memory
   usage is predictable.
