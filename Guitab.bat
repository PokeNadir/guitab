@echo off
title Guitab
chcp 65001 >nul
cd /d "%~dp0"
if not exist ".venv\Scripts\python.exe" (
  echo Guitab n'est pas encore installe sur cet ordinateur.
  echo Double-cliquez d'abord sur "Installer.bat", puis relancez "Guitab.bat".
  echo.
  pause
  exit /b 1
)
echo Demarrage de Guitab... votre navigateur va s'ouvrir tout seul.
echo.
".venv\Scripts\python.exe" -m guitab.server
if errorlevel 1 (
  echo.
  echo Guitab s'est arrete a cause d'une erreur. Le message ci-dessus indique la cause.
  echo Si l'installation est incomplete, relancez "Installer.bat".
  echo.
  pause
)
