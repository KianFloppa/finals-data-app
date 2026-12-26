import torch, torch.nn as nn, torch.nn.functional as F
def cb(i, o, k=3, s=1, d=1, g=1): return nn.Sequential(nn.Conv2d(i, o, k, s, padding=(k // 2) * d, dilation=d, groups=g, bias=False), nn.BatchNorm2d(o), nn.ReLU())
class Read(nn.Module):
    "2x32xW -> 96 letters x W/2"
    def __init__(s, n=96):
        super().__init__()
        s.a = cb(2, 16); s.b = cb(16, 32); s.b2 = cb(32, 32); s.c = cb(32, 64); s.c2 = cb(64, 64)
        s.d = nn.Sequential(nn.Conv2d(64, 128, (4, 1), bias=False), nn.BatchNorm2d(128), nn.ReLU())
        t = lambda d: nn.Sequential(nn.Conv2d(128, 128, (1, 5), padding=(0, 2 * d), dilation=(1, d), groups=128, bias=False), nn.BatchNorm2d(128), nn.ReLU(), nn.Conv2d(128, 128, 1, bias=False), nn.BatchNorm2d(128))
        s.t = nn.ModuleList([t(1), t(2), t(4), t(1)]); s.o = nn.Conv2d(128, n, 1)
    def forward(s, x):
        x = F.max_pool2d(s.a(x), 2); x = F.max_pool2d(s.b2(s.b(x)), (2, 1)); x = F.max_pool2d(s.c2(s.c(x)), (2, 1)); x = s.d(x)
        for m in s.t: x = F.relu(x + m(x))
        return s.o(x)[:, :, 0]
class Find(nn.Module):
    "2xHxW -> 1xH/2xW/2: the middle of each piece of text"
    def __init__(s):
        super().__init__(); s.a = cb(2, 12, 3, 2); s.b = cb(12, 24, 3, 2); s.b2 = cb(24, 24); s.c = cb(24, 32, 3, 2); s.c2 = cb(32, 32, 3, 1, 2); s.c3 = cb(32, 32, 3, 1, 4); s.u = cb(56, 24); s.v = cb(36, 12); s.o = nn.Conv2d(12, 1, 1)
    def forward(s, x):
        a = s.a(x); b = s.b2(s.b(a)); c = s.c3(s.c2(s.c(b)))
        up = lambda t, r: F.interpolate(t, size=r.shape[2:], mode="nearest")
        return s.o(s.v(torch.cat([up(s.u(torch.cat([up(c, b), b], 1)), a), a], 1)))
def norm(x):
    m = x.mean((2, 3), keepdim=True); return (x - m) / (((x - m) ** 2).mean((2, 3), keepdim=True).sqrt() + 8)
