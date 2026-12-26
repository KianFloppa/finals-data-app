import torch, pickle, glob, random, time, sys, numpy as np
from net import *
torch.set_num_threads(2); torch.manual_seed(1); random.seed(1)
def load(p):
    X = [np.load(f) for f in sorted(glob.glob(p + ".npy"))]; B = [b for f in sorted(glob.glob(p + ".pkl")) for b in pickle.load(open(f, "rb"))]; return np.concatenate(X), B
def mask(bs, H, W):
    m = np.zeros((H // 2, W // 2), np.float32); w = np.ones_like(m)
    for x0, x1, y0, y1 in bs:
        h = y1 - y0; q = h * .22; a, b, c, d = [int(round(v / 2)) for v in (x0, x1, y0 + q, y1 - q)]
        w[max(0, int(y0 / 2)):int(y1 / 2) + 2, max(0, a - 2):b + 3] = 2.5; m[c:max(d, c + 1), a:max(b, a + 1)] = 1
    return m, w
X, B = load("d/s[0-9]"); Xt, Bt = load("d/s900"); print(X.shape); M = [mask(b, *X.shape[2:]) for b in B]; Mt = [mask(b, *Xt.shape[2:]) for b in Bt]
net = Find(); print(sum(p.numel() for p in net.parameters())); E_ = int(sys.argv[1]); BS = 6; steps = E_ * (len(X) // BS); opt = torch.optim.AdamW(net.parameters(), 3e-3); sch = torch.optim.lr_scheduler.OneCycleLR(opt, 5e-3, total_steps=steps + 1, pct_start=.15); n = 0; run = 0; t0 = time.time()
def test():
    net.eval(); i = u = 0
    with torch.no_grad():
        for k in range(len(Xt)): p = net(norm(torch.from_numpy(Xt[k:k + 1]).float()))[0, 0] > 0; m = torch.from_numpy(Mt[k][0]) > 0; i += (p & m).sum().item(); u += (p | m).sum().item()
    net.train(); return i / u
for e in range(E_):
    o = list(range(len(X))); random.shuffle(o)
    for j in range(0, len(o) - BS + 1, BS):
        xs, ms, ws = [], [], []
        for k in o[j:j + BS]:
            y, x = random.randrange(0, 641 - 384, 2), random.randrange(0, 961 - 576, 2); a = X[k][:, y:y + 384, x:x + 576].astype(np.float32); m, w = M[k]; m, w = [q[y // 2:y // 2 + 192, x // 2:x // 2 + 288] for q in (m, w)]
            if random.random() < .1: a = 255 - a
            xs.append(a); ms.append(m); ws.append(w)
        x, m, w = [torch.from_numpy(np.stack(q)) for q in (xs, ms, ws)]; p = net(norm(x))[:, 0]; loss = (F.binary_cross_entropy_with_logits(p, m, reduction="none") * w).mean(); s = p.sigmoid(); loss = loss + 1 - (2 * (s * m).sum() + 1) / (s.sum() + m.sum() + 1)
        opt.zero_grad(); loss.backward(); opt.step(); sch.step(); n += 1; run = .97 * run + .03 * loss.item()
        if n % 50 == 0: print(n, steps, f"{run / (1 - .97 ** n):.3f} {time.time() - t0:.0f}s", flush=True)
    print("epoch", e + 1, f"overlap {test():.3f}", flush=True); torch.save(net.state_dict(), "find.pt")
