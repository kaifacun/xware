import { contextBridge, ipcRenderer } from 'electron';
import type { AppApi } from '../shared/app-api';

// renderer 에 내주는 문은 이 여섯뿐이다 (node 도 ipcRenderer 도 넘기지 않는다)
declare const __XWARE_VERSION__: string;

const api: AppApi = {
  version: __XWARE_VERSION__,
  preflight: (opts) => ipcRenderer.invoke('xware:preflight', opts),
  vmDetail: () => ipcRenderer.invoke('xware:vm-detail'),
  registration: () => ipcRenderer.invoke('xware:registration'),
  act: (action) => ipcRenderer.invoke('xware:act', action),
  saveCredentials: (input) => ipcRenderer.invoke('xware:save-credentials', input),
  copy: (text) => ipcRenderer.invoke('xware:copy', text),
};
contextBridge.exposeInMainWorld('xware', api);
