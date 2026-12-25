"""Fail CI if the desktop process exits during startup, even with status zero."""
import subprocess
import sys

with subprocess.Popen([sys.argv[1]]) as app:
    try:
        status = app.wait(timeout=10)
    except subprocess.TimeoutExpired:
        app.terminate()
        try:
            app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.kill()
    else:
        raise SystemExit(f"wterm exited during startup with status {status}")
