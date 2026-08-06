import { useMemo, useRef } from 'react';
import { Canvas, useFrame } from '@react-three/fiber';
import { OrbitControls } from '@react-three/drei';
import * as THREE from 'three';

export interface SpatialSpot {
  /** 3D position (e.g. tissue / MNI coordinates). */
  pos: [number, number, number];
  /** Expression value used to color the spot. */
  expr: number;
}

interface SpatialScatterProps {
  spots: SpatialSpot[];
  /** Spot render size. */
  size?: number;
}

// Simple viridis-like colormap over [0,1].
function colormap(t: number): THREE.Color {
  const x = Math.max(0, Math.min(1, t));
  const r = 0.267 + x * (0.0046 - 0.267) + x * x * (0.0);
  const g = 0.005 + x * (1.0 - 0.005);
  const b = 0.329 + x * (0.18 - 0.329);
  return new THREE.Color(r, g, b);
}

function Spots({ spots, size }: SpatialScatterProps) {
  const groupRef = useRef<THREE.Group>(null);

  const geometry = useMemo(() => {
    const g = new THREE.BufferGeometry();
    const positions = new Float32Array(spots.length * 3);
    const colors = new Float32Array(spots.length * 3);
    const maxExpr = spots.reduce((m, s) => Math.max(m, s.expr), 1e-6);
    spots.forEach((s, i) => {
      positions[i * 3] = s.pos[0];
      positions[i * 3 + 1] = s.pos[1];
      positions[i * 3 + 2] = s.pos[2];
      const c = colormap(s.expr / maxExpr);
      colors[i * 3] = c.r;
      colors[i * 3 + 1] = c.g;
      colors[i * 3 + 2] = c.b;
    });
    g.setAttribute('position', new THREE.BufferAttribute(positions, 3));
    g.setAttribute('color', new THREE.BufferAttribute(colors, 3));
    return g;
  }, [spots]);

  useFrame((_, delta) => {
    if (groupRef.current) groupRef.current.rotation.y += delta * 0.05;
  });

  return (
    <group ref={groupRef}>
      <points geometry={geometry}>
        <pointsMaterial size={size ?? 0.15} vertexColors sizeAttenuation />
      </points>
    </group>
  );
}

export function SpatialScatter({ spots, size }: SpatialScatterProps) {
  return (
    <Canvas camera={{ position: [0, 0, 8], fov: 50 }} dpr={[1, 2]}>
      <color attach="background" args={['#0b1020']} />
      <ambientLight intensity={0.7} />
      <pointLight position={[10, 10, 10]} intensity={0.8} />
      <Spots spots={spots} size={size} />
      <OrbitControls enablePan enableZoom enableRotate />
    </Canvas>
  );
}
