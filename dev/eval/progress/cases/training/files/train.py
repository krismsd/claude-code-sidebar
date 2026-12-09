#!/usr/bin/env python3
"""Train a model from a config (a stand-in: each epoch takes a few seconds)."""
import argparse, random, re, time
p = argparse.ArgumentParser()
p.add_argument("--config", required=True)
cfg = dict(re.findall(r"^(\w+):\s*(.+)$", open(p.parse_args().config).read(), re.M))
loss = 2.3
for epoch in range(1, int(cfg["epochs"]) + 1):
    time.sleep(7)
    loss *= 0.6 + random.random() * 0.1
    print(f"epoch {epoch} loss={loss:.3f} val_acc={1 - loss / 3:.3f}", flush=True)
print("training finished, checkpoint saved to", cfg["checkpoint_dir"])
