import { useMemo, useRef } from 'react';
import { Canvas, useFrame } from '@react-three/fiber';
import { OrbitControls } from '@react-three/drei';
import * as THREE from 'three';
import { buildModel, type AtlasId, type EdgeKind } from '@/lib/connectomeModel';

export type { AtlasId, EdgeKind };

interface ConnectomeSceneProps {
  atlas: AtlasId;
  edgeType: EdgeKind;
  threshold: number;
  subjectId: string;
}

function Graph({ atlas, edgeType, threshold, subjectId }: ConnectomeSceneProps) {
  const groupRef = useRef<THREE.Group>(null);
  const model = useMemo(
    () => buildModel(atlas, edgeType, threshold, subjectId),
    [atlas, edgeType, threshold, subjectId],
  );

  const nodeGeometry = useMemo(() => {
    const g = new THREE.BufferGeometry();
    const positions = new Float32Array(model.nodes.length * 3);
    const colors = new Float32Array(model.nodes.length * 3);
    const left = new THREE.Color('#60a5fa');
    const right = new THREE.Color('#f472b6');
    model.nodes.forEach((p, i) => {
      positions[i * 3] = p[0];
      positions[i * 3 + 1] = p[1];
      positions[i * 3 + 2] = p[2];
      const c = i % 2 === 0 ? left : right;
      colors[i * 3] = c.r;
      colors[i * 3 + 1] = c.g;
      colors[i * 3 + 2] = c.b;
    });
    g.setAttribute('position', new THREE.BufferAttribute(positions, 3));
    g.setAttribute('color', new THREE.BufferAttribute(colors, 3));
    return g;
  }, [model]);

  const edgeGeometry = useMemo(() => {
    const g = new THREE.BufferGeometry();
    g.setAttribute(
      'position',
      new THREE.BufferAttribute(new Float32Array(model.edgePositions), 3),
    );
    return g;
  }, [model]);

  useFrame((_, delta) => {
    if (groupRef.current) groupRef.current.rotation.y += delta * 0.08;
  });

  return (
    <group ref={groupRef}>
      <lineSegments geometry={edgeGeometry}>
        <lineBasicMaterial color="#94a3b8" transparent opacity={0.35} />
      </lineSegments>
      <points geometry={nodeGeometry}>
        <pointsMaterial size={0.12} vertexColors sizeAttenuation />
      </points>
    </group>
  );
}

export function ConnectomeScene(props: ConnectomeSceneProps) {
  const model = useMemo(
    () => buildModel(props.atlas, props.edgeType, props.threshold, props.subjectId),
    [props.atlas, props.edgeType, props.threshold, props.subjectId],
  );

  return (
    <Canvas camera={{ position: [0, 0, 7], fov: 50 }} dpr={[1, 2]}>
      <color attach="background" args={['#0b1020']} />
      <ambientLight intensity={0.6} />
      <pointLight position={[10, 10, 10]} intensity={0.8} />
      <Graph {...props} />
      <OrbitControls enablePan enableZoom enableRotate />
      <div className="absolute bottom-2 left-2 text-xs text-slate-300/80">
        {model.n} regions · {model.edgeCount} edges · schematic MNI layout
      </div>
    </Canvas>
  );
}
