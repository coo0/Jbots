// This external script only runs on the loader's controller and realm pages.
// No device code or manifest is changed. The page keeps its original CSP.
(function installControllerCompatibility() {
  const script = document.currentScript;
  const receipt = script.dataset.loader;
  const scope = new URL(".", location.href).href;

  // Safari and Firefox can report workerStart=0 for a response the worker
  // served. Supply the worker's actual fetch start only for its own responses
  // in this bundle. Missing, foreign and network timings still fail the host
  // guard. The receipt is local to the installed bundle, never sent upstream.
  const timing = globalThis.PerformanceResourceTiming?.prototype;
  const workerStart = timing && Object.getOwnPropertyDescriptor(timing, "workerStart");
  if (workerStart?.configurable && workerStart.get && receipt && navigator.serviceWorker?.controller) {
    Object.defineProperty(timing, "workerStart", {
      ...workerStart,
      get() {
        const native = workerStart.get.call(this);
        if (native !== 0 || !this.name.startsWith(scope)) return native;
        const event = this.serverTiming?.find(item => item.name === "obf-worker" && item.description.startsWith(receipt + ":"));
        if (!event) return native;
        const start = Number(event.description.slice(receipt.length + 1)) - performance.timeOrigin;
        return Number.isFinite(start) && start > 0 ? start : native;
      },
    });
  }

  // Only a wrapped-key handoff to a pre-fix host needs a legacy read.
  // Scope the adapter to this page's own connections to the controller DB.
  if (script.dataset.wrapped !== "1" || window !== window.top) return;
  const open = indexedDB.open;
  indexedDB.open = function (name) {
    const request = open.apply(this, arguments);
    if (name !== "openbitfun-controller") return request;
    request.addEventListener("success", () => {
      const db = request.result;
      const transaction = db.transaction;
      db.transaction = function (name) {
        const tx = transaction.apply(this, arguments);
        if (name !== "keys") return tx;
        const store = tx.objectStore(name);
        const get = store.get;
        const remove = store.delete;
        store.get = function (key) {
          if (key !== "device") return get.apply(this, arguments);
          // Legacy host resolves request.result on transaction completion.
          // A promise lets WebCrypto finish unwrapping outside the transaction.
          const read = get.call(this, "device-wrapped-v1");
          return { get result() { return restoreControllerKey(crypto.subtle, read.result); } };
        };
        store.delete = function (key) {
          if (key === "device") remove.call(this, "device-wrapped-v1");
          return remove.apply(this, arguments);
        };
        return tx;
      };
    });
    return request;
  };
})();
