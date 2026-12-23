import '@testing-library/jest-dom/vitest';
import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { App } from './App';

describe('App', () => {
  it('renders heading for users', () => {
    const view = render(<App />);
    expect(view.getByRole('heading', { name: 'PR Monitor' })).toBeInTheDocument();
  });
});
