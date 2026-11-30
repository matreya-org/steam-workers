#!/usr/bin/env python3
"""Запуск: python start.py   (страница-лаунчер откроется в браузере). Другие команды: python start.py --help"""
import os
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from steamworkers.cli import main  # noqa: E402

if __name__ == "__main__":
    main()
