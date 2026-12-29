import { createContext } from 'react';
import { Card } from './Card';

const Theme = createContext('');
const Badge = ({ label }: { label?: string }) => <span>{label}</span>;
const Parts = { Badge };

export const app = (
  <Theme.Provider value="dark">
    <Card title="Hello" />
    <Badge />
    <Parts.Badge label="New" />
  </Theme.Provider>
);
