@echo off
title Installation de Guitab
cd /d "%~dp0"
echo === Installation de Guitab ===
echo Cela telecharge environ 5 Go et peut prendre 10 a 30 minutes.
echo.
where python >nul 2>nul
if errorlevel 1 (
  echo Python est introuvable. Installez Python 3.13 depuis https://www.python.org/downloads/
  echo en cochant "Add python.exe to PATH", puis relancez ce fichier.
  pause
  exit /b 1
)
where ffmpeg >nul 2>nul
if errorlevel 1 (
  echo ffmpeg est introuvable. Installation avec winget...
  winget install --id Gyan.FFmpeg -e --accept-source-agreements --accept-package-agreements
  echo Si l'installation de ffmpeg a reussi, fermez cette fenetre et relancez "Installer.bat".
  pause
  exit /b 1
)
if not exist ".venv\Scripts\python.exe" python -m venv .venv || goto :erreur
".venv\Scripts\python.exe" -m pip install --upgrade pip || goto :erreur
echo.
echo [1/5] Detection des notes...
".venv\Scripts\python.exe" -m pip install --no-deps basic-pitch || goto :erreur
".venv\Scripts\python.exe" -m pip install -r requirements.txt || goto :erreur
echo.
echo [2/5] PyTorch (calcul sur carte graphique)...
".venv\Scripts\python.exe" -m pip install torch torchaudio --index-url https://download.pytorch.org/whl/cu128 || goto :optionnel
echo.
echo [3/5] Separation des instruments...
".venv\Scripts\python.exe" -m pip install demucs soundfile || goto :optionnel
echo.
echo [4/5] Detection des mesures...
".venv\Scripts\python.exe" -m pip install https://github.com/CPJKU/beat_this/archive/main.zip || goto :optionnel
echo.
echo [5/5] Modeles specialises (guitare seule, chant, instruments)...
where git >nul 2>nul
if errorlevel 1 (
  echo git est introuvable : ces modeles ne peuvent pas etre installes.
  echo Installez Git depuis https://git-scm.com/download/win puis relancez "Installer.bat".
  goto :optionnel
)
".venv\Scripts\python.exe" -m pip install "hf-midi-transcription @ git+https://github.com/xavriley/hf_midi_transcription.git" "mt3-infer @ git+https://github.com/openmirlab/mt3-infer.git" audioread "transformers==5.13.1" || goto :optionnel
echo.
echo Installation terminee. Double-cliquez sur "Guitab.bat" pour lancer Guitab.
pause
exit /b 0
:optionnel
echo.
echo Un module optionnel n'a pas pu etre installe. Guitab fonctionnera quand meme,
echo avec une precision reduite. Relancez "Installer.bat" plus tard pour reessayer.
pause
exit /b 0
:erreur
echo.
echo L'installation a echoue. Verifiez la connexion Internet puis relancez "Installer.bat".
pause
exit /b 1
