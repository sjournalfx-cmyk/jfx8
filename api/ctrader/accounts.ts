import type { VercelRequest, VercelResponse } from '@vercel/node';
import WebSocket from 'ws';

function getCredentials() {
  return {
    clientId: process.env.CTRADER_CLIENT_ID || '',
    clientSecret: process.env.CTRADER_CLIENT_SECRET || '',
  };
}

// Official cTrader Open API payload types
const PT = {
  APPLICATION_AUTH_REQ: 2100,
  GET_ACCOUNTS_BY_ACCESS_TOKEN_REQ: 2149,
  ERROR_RES: 2142,
};

interface PendingReq {
  resolve: (val: any) => void;
  reject: (err: any) => void;
}

/**
 * Connects to a cTrader Open API proxy (demo or live), authenticates the
 * application, then fetches the account list for the given access token.
 */
function fetchAccountsFromHost(
  host: string,
  accessToken: string,
  clientId: string,
  clientSecret: string,
  errors: string[] = [],
): Promise<any[]> {
  return new Promise((resolve) => {
    let ws: WebSocket;
    try {
      ws = new WebSocket(`wss://${host}:5036`);
    } catch {
      resolve([]);
      return;
    }

    const timeout = setTimeout(() => {
      errors.push(`${host}: timeout`);
      try { ws.close(); } catch { /* ignore */ }
      resolve([]);
    }, 15000);

    let settled = false;
    const done = (val: any[]) => {
      if (!settled) {
        settled = true;
        clearTimeout(timeout);
        try { ws.close(); } catch { /* ignore */ }
        resolve(val);
      }
    };

    let msgId = 0;
    const pending = new Map<string, PendingReq>();

    const send = (payloadType: number, payload: Record<string, any>): Promise<any> =>
      new Promise((res2, rej2) => {
        const clientMsgId = `srv_${++msgId}`;
        pending.set(clientMsgId, { resolve: res2, reject: rej2 });
        ws.send(JSON.stringify({ clientMsgId, payloadType, payload }));
      });

    ws.on('message', (data) => {
      try {
        const msg = JSON.parse(data.toString());
        if (msg.clientMsgId && pending.has(msg.clientMsgId)) {
          const p = pending.get(msg.clientMsgId)!;
          pending.delete(msg.clientMsgId);
          if (msg.payloadType === PT.ERROR_RES) {
            p.reject(new Error([msg.payload?.errorCode, msg.payload?.description].filter(Boolean).join(': ') || 'cTrader error'));
          } else {
            p.resolve(msg.payload);
          }
        }
      } catch { /* ignore parse errors */ }
    });

    ws.on('error', (e: any) => { errors.push(`${host}: socket ${e?.message || 'error'}`); done([]); });
    ws.on('close', () => done([]));

    ws.on('open', async () => {
      try {
        // 1. Authenticate the application
        await send(PT.APPLICATION_AUTH_REQ, {
          clientId,
          clientSecret,
        });

        // 2. Get accounts by access token (payloadType 2149)
        const accountList = await send(PT.GET_ACCOUNTS_BY_ACCESS_TOKEN_REQ, {
          accessToken,
        });

        const raw = accountList?.ctidTraderAccount || [];

        const mapped = raw.map((acc: any) => ({
          ctidTraderAccountId: Number(acc.ctidTraderAccountId),
          login: String(acc.traderLogin ?? acc.login ?? ''),
          server: acc.server || '',
          // Use the native isLive field — do NOT infer from host
          isDemo: !acc.isLive,
          currency: acc.currency || 'USD',
          balance: undefined as number | undefined,
          equity: undefined as number | undefined,
          profit: undefined as number | undefined,
          margin: undefined as number | undefined,
          freeMargin: undefined as number | undefined,
          name: acc.name || `Account #${acc.traderLogin ?? acc.ctidTraderAccountId}`,
          depositAssetId: Number(acc.depositAssetId ?? 0),
        }));

        done(mapped);
      } catch (e: any) {
        errors.push(`${host}: ${e?.message || 'request failed'}`);
        done([]);
      }
    });
  });
}

/**
 * Fallback: Spotware Connect REST API lists the trading accounts an access
 * token was granted, without needing an application-auth WebSocket session.
 */
async function fetchAccountsViaRest(accessToken: string, errors: string[]): Promise<any[]> {
  try {
    const r = await fetch(`https://api.spotware.com/connect/tradingaccounts?access_token=${encodeURIComponent(accessToken)}`);
    const body: any = await r.json().catch(() => ({}));
    if (!r.ok) {
      errors.push(`rest: HTTP ${r.status} ${body?.error?.description || body?.description || ''}`.trim());
      return [];
    }
    const list: any[] = Array.isArray(body?.data) ? body.data : [];
    return list.map((acc: any) => {
      const scale = Math.pow(10, Number(acc.moneyDigits ?? 2));
      const bal = acc.balance != null ? Number(acc.balance) / scale : undefined;
      return {
        ctidTraderAccountId: Number(acc.accountId),
        login: String(acc.accountNumber ?? ''),
        server: acc.brokerName || '',
        isDemo: !acc.live,
        currency: acc.depositCurrency || 'USD',
        balance: bal,
        equity: undefined as number | undefined,
        profit: undefined as number | undefined,
        margin: undefined as number | undefined,
        freeMargin: undefined as number | undefined,
        name: `${acc.brokerTitle || acc.brokerName || 'Account'} #${acc.accountNumber ?? acc.accountId}`,
        depositAssetId: 0,
      };
    }).filter((a: any) => Number.isFinite(a.ctidTraderAccountId));
  } catch (e: any) {
    errors.push(`rest: ${e?.message || 'failed'}`);
    return [];
  }
}

export default async function handler(req: VercelRequest, res: VercelResponse) {
  res.setHeader('Content-Type', 'application/json');
  // This is called by the same-origin SPA. Avoid a shared startup dependency
  // here so this Vercel Function can always initialize independently.
  res.setHeader('Access-Control-Allow-Methods', 'GET, OPTIONS');
  res.setHeader('Access-Control-Allow-Headers', 'Content-Type, Authorization');

  if (req.method === 'OPTIONS') {
    res.status(204).end();
    return;
  }

  const authHeader = req.headers['authorization'] || '';
  const accessToken = authHeader.replace(/^Bearer\s+/i, '').trim();

  if (!accessToken) {
    res.status(401).json({ error: 'Missing Authorization header' });
    return;
  }

  const { clientId, clientSecret } = getCredentials();
  if (!clientId || !clientSecret) {
    res.status(503).json({
      error: 'cTrader OAuth credentials are not configured for this deployment',
      missing: [!clientId && 'CTRADER_CLIENT_ID', !clientSecret && 'CTRADER_CLIENT_SECRET'].filter(Boolean),
    });
    return;
  }

  try {
    const errors: string[] = [];
    const [demoAccs, liveAccs] = await Promise.all([
      fetchAccountsFromHost('demo.ctraderapi.com', accessToken, clientId, clientSecret, errors),
      fetchAccountsFromHost('live.ctraderapi.com', accessToken, clientId, clientSecret, errors),
    ]);

    // Merge and deduplicate by ctidTraderAccountId (both endpoints return all accounts)
    let merged = [...demoAccs, ...liveAccs];
    if (merged.length === 0) {
      merged = await fetchAccountsViaRest(accessToken, errors);
    }
    const seen = new Map<number, any>();
    for (const acc of merged) {
      if (!seen.has(acc.ctidTraderAccountId)) {
        seen.set(acc.ctidTraderAccountId, acc);
      }
    }
    const all = Array.from(seen.values());

    if (all.length === 0 && errors.length > 0) {
      console.error('cTrader accounts: none returned', errors);
      res.status(502).json({ error: `cTrader returned no accounts (${errors.join('; ')})`, accounts: [] });
      return;
    }

    res.status(200).json({ accounts: all });
  } catch (err) {
    console.error('cTrader accounts endpoint error:', err);
    res.status(500).json({
      error: err instanceof Error ? err.message : 'Failed to fetch accounts',
    });
  }
}
