#!/usr/bin/env python3
"""Runs a command in a terminal of its own and answers every password prompt
with $TYPED, as somebody at the keyboard would: only once the terminal has
stopped showing what is typed. Fails when a prompt never hides it.

    TYPED=throwaway scripts/test-hidden-input.py <prompts> <command>...

<prompts> is how many there must be. With $EARLY the password is typed twice,
without waiting, when the output matches it: somebody who pastes it too soon,
sees nothing and pastes again.
Then the prompt after it isn't answered again.
"""
import os
import pty
import re
import select
import sys
import termios
import time

typed, prompts, command = os.environ["TYPED"], int(sys.argv[1]), sys.argv[2:]
child, terminal = pty.fork()
if child == 0:
    os.execvp(command[0], command)

early = os.environ.get("EARLY")
seen, answered, end = "", 0, time.time() + 120
problem, skip = None, False
while time.time() < end:
    if select.select([terminal], [], [], 0.2)[0]:
        try:
            data = os.read(terminal, 4096)
        except OSError:  # Linux: the command has ended
            break
        if not data:
            break
        seen += data.decode(errors="replace")
    if early and re.search(early, seen):
        os.write(terminal, (typed + "\n").encode())
        time.sleep(0.7)
        os.write(terminal, (typed + "\n").encode())
        answered += 1
        early = None
        skip = True
        continue
    if skip and re.search(r"(?i)password[^\n:]*: *$", seen.replace("\r", "")):
        skip = False
        seen += " <typed before>\n"
        continue
    if re.search(r"(?i)password[^\n:]*: *$", seen.replace("\r", "")):
        # The prompt comes a moment before the terminal hides what is typed.
        hidden = time.time() + 10
        while termios.tcgetattr(terminal)[3] & termios.ECHO and time.time() < hidden:
            time.sleep(0.05)
        if termios.tcgetattr(terminal)[3] & termios.ECHO:
            problem = "a prompt would show the password"
            break
        os.write(terminal, (typed + "\n").encode())
        seen += " <typed>\n"
        answered += 1
else:
    problem = "it didn't end"
if problem:
    os.close(terminal)
    os.kill(child, 9)
code = os.waitstatus_to_exitcode(os.waitpid(child, 0)[1])
if not problem and typed in seen:
    problem = "the password was shown"
if not problem and answered != prompts:
    problem = f"{answered} prompts, not {prompts}"
if not problem and code != 0:
    problem = f"it failed ({code})"
if problem:
    sys.exit(f"{seen}\n✗ {problem}")
print(f"✓ {answered} passwords, none shown")
