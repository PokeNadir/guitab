@echo off
title Mise a jour de Guitab
cd /d "%~dp0"
if not exist ".venv\Scripts\python.exe" (
  echo Guitab n'est pas installe : lancez d'abord "Installer.bat".
  pause
  exit /b 1
)
echo Mise a jour du module de telechargement YouTube...
".venv\Scripts\python.exe" -m pip install --upgrade yt-dlp
echo.
echo Termine. Vous pouvez relancer Guitab.
pause
