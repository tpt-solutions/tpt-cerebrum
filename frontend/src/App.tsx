import { Routes, Route } from 'react-router-dom';
import { Layout } from './components/Layout';
import { Dashboard } from './pages/Dashboard';
import { ConnectomeViewer } from './pages/ConnectomeViewer';
import { ElectrophysiologyViewer } from './pages/ElectrophysiologyViewer';
import { SpatialTranscriptomicsViewer } from './pages/SpatialTranscriptomicsViewer';
import { SimulationViewer } from './pages/SimulationViewer';
import { BehavioralDashboard } from './pages/BehavioralDashboard';
import { Settings } from './pages/Settings';
import { Login } from './pages/Login';

function App() {
  return (
    <Routes>
      <Route path="/login" element={<Login />} />
      <Route element={<Layout />}>
        <Route path="/" element={<Dashboard />} />
        <Route path="/connectome" element={<ConnectomeViewer />} />
        <Route path="/electrophysiology" element={<ElectrophysiologyViewer />} />
        <Route path="/spatial" element={<SpatialTranscriptomicsViewer />} />
        <Route path="/simulation" element={<SimulationViewer />} />
        <Route path="/behavioral" element={<BehavioralDashboard />} />
        <Route path="/settings" element={<Settings />} />
      </Route>
    </Routes>
  );
}

export default App;