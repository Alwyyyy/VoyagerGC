// Voyager GC Cloud Relay for Deno Deploy (100% free, no credit card required).
// Supports both single-isolate local routing and cross-isolate routing via BroadcastChannel.

interface LocalHost {
  ws: WebSocket;
  wanHint: string | null;
}

interface LocalClient {
  ws: WebSocket;
  hostKey: string;
}

type BusMessage =
  | { kind: "join_probe"; hostKey: string; clientId: number; clientWanHint: string | null }
  | { kind: "host_ready"; hostKey: string; clientId: number; wanHint: string | null }
  | { kind: "h2c"; cid: number; data: Uint8Array }
  | { kind: "c2h"; hostKey: string; cid: number; data: Uint8Array };

const hosts = new Map<string, LocalHost>();
const clients = new Map<number, LocalClient>();
const pendingJoins = new Map<number, { ws: WebSocket; timer: number }>();

const bus = new BroadcastChannel("voyager-relay");

function makeClientId(): number {
  const arr = new Uint32Array(1);
  crypto.getRandomValues(arr);
  return arr[0] === 0 ? 1 : arr[0];
}

function sendJson(ws: WebSocket, payload: unknown) {
  if (ws.readyState === WebSocket.OPEN) {
    ws.send(JSON.stringify(payload));
  }
}

function sendToHost(hostWs: WebSocket, clientId: number, payload: Uint8Array) {
  if (hostWs.readyState !== WebSocket.OPEN) return;
  const framed = new Uint8Array(4 + payload.byteLength);
  const view = new DataView(framed.buffer);
  view.setUint32(0, clientId, true);
  framed.set(payload, 4);
  hostWs.send(framed);
}

bus.onmessage = (ev: MessageEvent<BusMessage>) => {
  const msg = ev.data;
  if (msg.kind === "join_probe") {
    const h = hosts.get(msg.hostKey);
    if (h && h.ws.readyState === WebSocket.OPEN) {
      bus.postMessage({
        kind: "host_ready",
        hostKey: msg.hostKey,
        clientId: msg.clientId,
        wanHint: h.wanHint,
      } satisfies BusMessage);
      sendJson(h.ws, {
        type: "client_joined",
        client_id: msg.clientId,
        client_wan_hint: msg.clientWanHint,
      });
    }
  } else if (msg.kind === "host_ready") {
    const pending = pendingJoins.get(msg.clientId);
    if (pending) {
      clearTimeout(pending.timer);
      pendingJoins.delete(msg.clientId);
      sendJson(pending.ws, {
        type: "host_ready",
        client_id: msg.clientId,
        wan_hint: msg.wanHint,
      });
    }
  } else if (msg.kind === "h2c") {
    const c = clients.get(msg.cid);
    if (c && c.ws.readyState === WebSocket.OPEN) {
      c.ws.send(msg.data);
    }
  } else if (msg.kind === "c2h") {
    const h = hosts.get(msg.hostKey);
    if (h) {
      sendToHost(h.ws, msg.cid, msg.data);
    }
  }
};

Deno.serve((req: Request) => {
  if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") {
    return new Response(
      JSON.stringify({ service: "voyager-relay", status: "ok", runtime: "deno-deploy" }),
      {
        status: 200,
        headers: { "content-type": "application/json; charset=utf-8" },
      },
    );
  }

  const { socket, response } = Deno.upgradeWebSocket(req);
  socket.binaryType = "arraybuffer";

  let roleHostKey: string | null = null;
  let roleClient: { id: number; hostKey: string } | null = null;

  socket.onmessage = (ev) => {
    if (typeof ev.data === "string") {
      try {
        const ctrl = JSON.parse(ev.data);
        if (ctrl.type === "register_host" && typeof ctrl.host_key === "string") {
          roleHostKey = ctrl.host_key;
          hosts.set(ctrl.host_key, {
            ws: socket,
            wanHint: typeof ctrl.wan_hint === "string" ? ctrl.wan_hint : null,
          });
          sendJson(socket, { type: "registered", host_key: ctrl.host_key });
        } else if (ctrl.type === "join_client" && typeof ctrl.host_key === "string") {
          const clientId = makeClientId();
          const clientWanHint =
            typeof ctrl.client_wan_hint === "string" ? ctrl.client_wan_hint : null;
          roleClient = { id: clientId, hostKey: ctrl.host_key };
          clients.set(clientId, { ws: socket, hostKey: ctrl.host_key });

          const localHost = hosts.get(ctrl.host_key);
          if (localHost && localHost.ws.readyState === WebSocket.OPEN) {
            sendJson(socket, {
              type: "host_ready",
              client_id: clientId,
              wan_hint: localHost.wanHint,
            });
            sendJson(localHost.ws, {
              type: "client_joined",
              client_id: clientId,
              client_wan_hint: clientWanHint,
            });
          } else {
            const timer = setTimeout(() => {
              pendingJoins.delete(clientId);
              sendJson(socket, { type: "host_offline" });
            }, 800);
            pendingJoins.set(clientId, { ws: socket, timer });
            bus.postMessage({
              kind: "join_probe",
              hostKey: ctrl.host_key,
              clientId,
              clientWanHint,
            } satisfies BusMessage);
          }
        }
      } catch {
        // Ignore malformed control JSON
      }
      return;
    }

    if (ev.data instanceof ArrayBuffer) {
      const bytes = new Uint8Array(ev.data);
      if (roleHostKey !== null) {
        if (bytes.byteLength > 4) {
          const cid = new DataView(bytes.buffer, bytes.byteOffset, 4).getUint32(0, true);
          const payload = bytes.subarray(4);
          const localClient = clients.get(cid);
          if (localClient && localClient.ws.readyState === WebSocket.OPEN) {
            localClient.ws.send(payload);
          } else {
            bus.postMessage({ kind: "h2c", cid, data: payload } satisfies BusMessage);
          }
        }
      } else if (roleClient !== null) {
        const localHost = hosts.get(roleClient.hostKey);
        if (localHost && localHost.ws.readyState === WebSocket.OPEN) {
          sendToHost(localHost.ws, roleClient.id, bytes);
        } else {
          bus.postMessage({
            kind: "c2h",
            hostKey: roleClient.hostKey,
            cid: roleClient.id,
            data: bytes,
          } satisfies BusMessage);
        }
      }
    }
  };

  socket.onclose = () => {
    if (roleHostKey !== null) {
      const cur = hosts.get(roleHostKey);
      if (cur?.ws === socket) {
        hosts.delete(roleHostKey);
      }
    }
    if (roleClient !== null) {
      clients.delete(roleClient.id);
      const p = pendingJoins.get(roleClient.id);
      if (p) {
        clearTimeout(p.timer);
        pendingJoins.delete(roleClient.id);
      }
    }
  };

  return response;
});
