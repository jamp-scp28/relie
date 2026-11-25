@echo off
rem Double-click to start Relie (desktop app). Pass options through, e.g.:  start.cmd -ServerOnly
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0start.ps1" %*
