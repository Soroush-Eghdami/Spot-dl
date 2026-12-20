import React from 'react'
import { createRoot } from 'react-dom/client'
import App from './App'
import { api } from './api'
import './styles.css'

// The UI still talks to `window.api`; only this wrapper knows it is Tauri.
window.api = api

createRoot(document.getElementById('root')!).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
)
