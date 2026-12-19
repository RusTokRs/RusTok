import { Metadata } from 'next';
import SignUpViewPage from '@rustok/auth-admin/sign-up';

export const metadata: Metadata = {
  title: 'Sign Up | RusTok Admin',
  description: 'Create a new RusTok Admin account.'
};

export default function Page() {
  return <SignUpViewPage />;
}
