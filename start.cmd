@echo off
rem Double-click to start Relie (server + UI). Pass options through, e.g.:  start.cmd -Voice
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0start.ps1" %*
